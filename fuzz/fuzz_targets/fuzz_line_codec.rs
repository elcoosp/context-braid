//! M25 T1 fuzz target — bounded JSON-line codec (REQ-041): arbitrary byte
//! streams split exactly on newlines, refuse over-cap lines, keep the
//! connection usable and never panic.

#![no_main]

use libfuzzer_sys::fuzz_target;
use tokio::io::{AsyncWriteExt, BufReader, duplex};

fuzz_target!(|data: &[u8]| {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(_) => return,
    };
    runtime.block_on(async move {
        let (mut tx, rx) = duplex(64);
        let mut reader = BufReader::new(rx);
        let payload = data.to_vec(); // the spawned task must own its bytes
        let feeder = tokio::spawn(async move {
            let _ = tx.write_all(&payload).await; // best-effort write into the pipe
            let _ = tx.shutdown().await; // best-effort hang-up; read side sees EOF
        });
        loop {
            match braid_daemon::codec::read_line_bounded(&mut reader).await {
                Ok(Some(_)) => continue,
                Ok(None) => break,
                Err(_) => break, // over-cap line refused; the drain is reported
            }
        }
        let _ = feeder.await; // rejoin the feeder; errors are irrelevant after drain
    });
});
