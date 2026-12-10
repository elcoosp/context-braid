//! The S3-compatible bucket drop transport (M135 T1): AWS SigV4-signed
//! `ListObjectsV2` / GET / DELETE against a user-configured endpoint
//! (INV-08: network only to the destination the user wrote down).

use super::{
    DropEntry, DropFetchPlan, DropHttp, DropHttpResponse, DropListing, DropTransport,
    TransportPollState,
};
use anyhow::{Context, Result, anyhow};
use hmac::Hmac;
use sha2::Sha256;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use std::fmt::Write as _;

/// The S3-compatible bucket transport (M135 T1): AWS SigV4-signed
/// `ListObjectsV2` / GET / DELETE against a user-configured endpoint
/// (INV-08: network only to the destination the user wrote down).
pub struct S3Transport {
    http: Arc<dyn DropHttp>,
    host: String,
    bucket: String,
    prefix: String,
    access_key_id: String,
    secret_access_key: String,
    /// The injectable clock (deterministic tests and bench; production
    /// uses the wall clock).
    now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl S3Transport {
    /// Builds the S3 transport with the wall clock (tests and the bench
    /// inject a fixed one through direct construction).
    pub(crate) fn new(
        http: Arc<dyn DropHttp>,
        host: String,
        bucket: String,
        prefix: String,
        access_key_id: String,
        secret_access_key: String,
    ) -> Self {
        Self {
            http,
            host,
            bucket,
            prefix,
            access_key_id,
            secret_access_key,
            now_ms: Arc::new(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .try_into()
                    .unwrap_or(u64::MAX)
            }),
        }
    }
}

/// The `SigV4` region scope. Single-region default: compatible endpoints
/// (`MinIO` and friends) accept `us-east-1`, and the drop endpoint is
/// user-configured, not discovered.
pub const S3_REGION: &str = "us-east-1";

/// The bounded listing page (INV-13): `ListObjectsV2` caps at 1000 keys
/// per call; the ingestor's consumed-set bounds the work per turn.
const S3_MAX_ENTRIES: usize = 1000;

type HmacSha256 = Hmac<Sha256>;

fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    use hmac::Mac as _;
    let mut mac = HmacSha256::new_from_slice(key)
        .map_err(|_| anyhow!("sigv4 key derivation failed (invalid key length)"))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().to_vec())
}

/// Percent-encodes per RFC 3986 for the `SigV4` canonical request: only
/// the unreserved characters survive; `/` is kept (path encoding).
#[must_use]
pub(crate) fn aws_uri_encode(raw: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let unreserved = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~')
            || (keep_slash && byte == b'/');
        if unreserved {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn utc_stamp(now_ms: u64) -> (String, String) {
    // The SigV4 stamps are UTC; derive them from the epoch day math
    // without pulling a chrono dependency (the daemon has none).
    let secs = now_ms / 1000;
    let days = secs / 86_400;
    let rest = secs % 86_400;
    let (hour, minute, second) = (rest / 3_600, (rest % 3_600) / 60, rest % 60);
    let (year, month, day) = civil_from_days(i64::try_from(days).unwrap_or(0));
    (
        // SigV4 x-amz-date is basic-format ISO 8601: YYYYMMDDTHHMMSSZ.
        format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z"),
        format!("{year:04}{month:02}{day:02}"),
    )
}

/// Days-since-epoch → civil date (Howard Hinnant's algorithm; the same
/// math `chrono`/`time` use, inlined to keep the daemon's dependency tree
/// unchanged apart from `hmac`).
fn civil_from_days(days: i64) -> (i64, u64, u64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    // The Hinnant derivation keeps `doy`/`mp` non-negative by construction,
    // so a failed conversion only clamps to the epoch (INV-15: no guessing
    // beyond a deterministic floor).
    let day = u64::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(0);
    let month = u64::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(0);
    (if month <= 2 { year + 1 } else { year }, month, day)
}

impl S3Transport {
    /// The `SigV4` request headers for one call (the host, content-hash and
    /// date headers plus the `Authorization` header).
    fn signed_headers(
        &self,
        method: &str,
        uri_path: &str,
        canonical_query: &str,
        payload: &[u8],
    ) -> Result<Vec<(String, String)>> {
        use sha2::Digest as _;
        let now_ms = (self.now_ms)();
        let (amz_date, date_stamp) = utc_stamp(now_ms);
        let payload_hash = format!("{:x}", Sha256::digest(payload));
        let canonical_headers = format!(
            "host:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n",
            host = self.host
        );
        let signed_headers = "host;x-amz-content-sha256;x-amz-date";
        let canonical_request = format!(
            "{method}\n{uri_path}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
        );
        let scope = format!("{date_stamp}/{S3_REGION}/s3/aws4_request");
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{:x}",
            Sha256::digest(canonical_request.as_bytes())
        );
        let k_date = hmac_sha256(
            format!("AWS4{}", self.secret_access_key).as_bytes(),
            date_stamp.as_bytes(),
        )?;
        let k_region = hmac_sha256(&k_date, S3_REGION.as_bytes())?;
        let k_service = hmac_sha256(&k_region, b"s3")?;
        let k_signing = hmac_sha256(&k_service, b"aws4_request")?;
        let signature = {
            use hmac::Mac as _;
            let mut mac = HmacSha256::new_from_slice(&k_signing)
                .map_err(|_| anyhow!("sigv4 signing key derivation failed"))?;
            mac.update(string_to_sign.as_bytes());
            format!("{:x}", mac.finalize().into_bytes())
        };
        Ok(vec![
            ("Host".into(), self.host.clone()),
            ("x-amz-content-sha256".into(), payload_hash),
            ("x-amz-date".into(), amz_date),
            (
                "Authorization".into(),
                format!(
                    "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
                    self.access_key_id
                ),
            ),
        ])
    }

    fn object_path(&self, key: &str) -> String {
        let key = key.trim_start_matches('/');
        format!("/{}/{}", self.bucket, aws_uri_encode(key, true))
    }

    async fn s3_request(
        &self,
        method: &str,
        uri_path: &str,
        canonical_query: &str,
        url: &str,
    ) -> Result<DropHttpResponse> {
        let headers = self.signed_headers(method, uri_path, canonical_query, b"")?;
        let response = self
            .http
            .request(method, url, &headers, None)
            .await
            .context("s3 drop request failed")?;
        Ok(response)
    }
}

#[async_trait::async_trait]
impl DropTransport for S3Transport {
    fn kind(&self) -> &'static str {
        "s3"
    }

    async fn list(
        &self,
        _state: Option<&TransportPollState>,
    ) -> Result<(DropListing, TransportPollState)> {
        // S3 listings carry no cheap conditional token — the poll budget
        // (≤ 3 per turn, the scheduler) bounds the cost instead, so the
        // state stays empty and `unchanged` stays honest `false` (INV-15).
        let prefix = aws_uri_encode(&self.prefix, true);
        let canonical_query = format!("list-type=2&prefix={prefix}");
        let url = format!(
            "https://{}/{}?list-type=2&prefix={prefix}",
            self.host, self.bucket
        );
        let response = self
            .s3_request("GET", &format!("/{}", self.bucket), &canonical_query, &url)
            .await?;
        if response.status < 200 || response.status >= 300 {
            return Err(anyhow!("s3 listing failed: HTTP {}", response.status));
        }
        let entries = parse_s3_listing(&response.body)?;
        Ok((
            DropListing {
                entries: entries.into_iter().take(S3_MAX_ENTRIES).collect(),
                unchanged: false,
            },
            TransportPollState::default(),
        ))
    }

    async fn fetch_plan(&self, entry: &DropEntry) -> Result<DropFetchPlan> {
        let uri_path = self.object_path(&entry.id);
        let url = format!("https://{}{uri_path}", self.host);
        Ok(DropFetchPlan {
            url,
            headers: self.signed_headers("GET", &uri_path, "", b"")?,
        })
    }

    async fn delete(&self, entry: &DropEntry) -> Result<()> {
        let uri_path = self.object_path(&entry.id);
        let url = format!("https://{}{uri_path}", self.host);
        let response = self.s3_request("DELETE", &uri_path, "", &url).await?;
        if response.status < 200 || response.status >= 300 {
            return Err(anyhow!("s3 delete failed: HTTP {}", response.status));
        }
        Ok(())
    }
}

/// The minimal `ListObjectsV2` reader (INV-11: the XML is untrusted data —
/// `roxmltree` parses it totally, no panics, no execution).
pub(crate) fn parse_s3_listing(body: &[u8]) -> Result<Vec<DropEntry>> {
    let text = std::str::from_utf8(body).context("s3 listing is not UTF-8")?;
    let document = roxmltree::Document::parse(text).context("invalid s3 listing XML")?;
    let mut entries = Vec::new();
    for node in document
        .descendants()
        .filter(|node| node.has_tag_name("Contents"))
    {
        let key = node
            .children()
            .find(|child| child.has_tag_name("Key"))
            .and_then(|child| child.text())
            .unwrap_or_default();
        let size = node
            .children()
            .find(|child| child.has_tag_name("Size"))
            .and_then(|child| child.text())
            .and_then(|text| text.trim().parse::<u64>().ok())
            .unwrap_or(0);
        if key.is_empty() {
            continue;
        }
        let name = key.rsplit('/').next().unwrap_or(key).to_string();
        entries.push(DropEntry {
            id: key.to_string(),
            name,
            size,
        });
    }
    Ok(entries)
}
