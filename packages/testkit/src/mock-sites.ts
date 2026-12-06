/**
 * M26 T2 — mock agent sites (`docs/milestones/M26.md`): tiny local HTTP
 * servers replicating the DOM, the ZIP download endpoint and the streaming
 * endpoint of every supported agent platform, so the fixture capture tool
 * (T1), the fixture corpus (A1) and the background-worker tests (T3) run
 * against deterministic local content instead of live vendor sites.
 *
 * The page builder is pure: `buildMockPage(platform, state)` renders the
 * exact DOM the extractor selectors (M26 A1: "Each supported platform has
 * >= 5 state fixtures and tests") are supposed to read, and declares the
 * status the page represents. Fixtures captured from these pages therefore
 * have ground truth that is independent of the extractor under test.
 */
import http from 'node:http';

/** Canonical host the capture tool rewrites mock ZIP URLs to, so fixture
 * expectations do not depend on the ephemeral port of a local server. */
export const MOCK_ZIP_HOST = 'mock.contextbraid.test';

/** A minimal but structurally valid PKZIP local-file header ("PK\x03\x04"). */
export const ZIP_BYTES = new Uint8Array([
  0x50, 0x4b, 0x03, 0x04, 0x14, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
]);

export const MOCK_PLATFORMS = [
  'zai',
  'qwen',
  'gemini',
  'google',
  'google-fr',
  'deepseek',
  'claude',
  'chatgpt',
  'perplexity',
  'mistral',
  'grok',
  'microsoft-copilot',
] as const;

export const MOCK_STATES = [
  'idle',
  'working',
  'needs_attention',
  'completed_button_zip',
  'completed_direct_zip',
  'error',
  'login',
  'limit',
] as const;

export type MockPlatform = (typeof MOCK_PLATFORMS)[number];
export type MockState = (typeof MOCK_STATES)[number];

export interface MockPage {
  html: string;
  /** The status the page DOM represents — ground truth for the fixture manifest. */
  declaredStatus: 'idle' | 'working' | 'needs_attention' | 'completed';
  /** The direct-download URL the page exposes, if any (canonical mock host). */
  declaredZipUrl: string | null;
}

/** The per-platform conversation prompt markup, matching the user-prompt
 * selectors in the extension's `DEFAULT_RULES`. */
function promptMarkup(platform: MockPlatform): string {
  const text = `Fixture prompt for ${platform}`;
  switch (platform) {
    case 'zai':
      return `<nav><span class="VndcI" title="${text}">${text}</span></nav>\n      <div data-user-bubble="true">${text}</div>`;
    case 'qwen':
      return `<div data-message-author-role="user">${text}</div>`;
    case 'gemini':
      return `<div data-role="user">${text}</div>`;
    case 'google':
    case 'google-fr':
      return `<nav><span title="${text}">${text}</span></nav>`;
    case 'deepseek':
    case 'claude':
    case 'chatgpt':
    case 'perplexity':
    case 'mistral':
    case 'grok':
    case 'microsoft-copilot':
      return `<div data-message-author-role="user">${text}</div>`;
  }
}

/** The per-state conversation body: what makes a page idle, working,
 * needs-attention or completed (with the two ZIP shapes the extractor
 * distinguishes: in-page button vs direct URL). */
function stateMarkup(platform: MockPlatform, state: MockState): string {
  switch (state) {
    case 'idle':
      return '<div data-message-author-role="assistant">All set.</div>';
    case 'working':
      return [
        '<div data-slot="agent-thinking">',
        '  <div data-slot="agent-thinking-label">Running tests</div>',
        '</div>',
        '<button aria-label="Stop">Stop</button>',
      ].join('\n      ');
    case 'needs_attention':
      if (platform === 'zai') {
        return '<div id="aliyunCaptcha-float-wrapper"><div id="aliyunCaptcha-captcha-body">Verify</div></div>';
      }
      return "<iframe src='https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/x'></iframe>";
    case 'completed_button_zip':
      return [
        '<ul>',
        '  <li class="group/item">',
        '    <span>report</span>',
        '    <span>&middot; zip</span>',
        '    <button title="Download file">Download</button>',
        '  </li>',
        '</ul>',
      ].join('\n      ');
    case 'completed_direct_zip': {
      const url = directZipUrl(platform);
      return `<a href="${url}" download="report.zip">report.zip</a>`;
    }
    case 'error':
      return '<div role="alert" data-kind="response-error">Something went wrong while running the task. Please try again.</div>';
    case 'login':
      return "<iframe src='https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/b/turnstile'></iframe>";
    case 'limit':
      return '<div role="alert" data-kind="usage-limit">You have reached your usage limit. Try again later.</div>';
  }
}

/** The canonical direct-download URL for a platform (rewritten to the
 * stable mock host by the capture tool, kept stable across ports). */
export function directZipUrl(platform: MockPlatform): string {
  return `https://${MOCK_ZIP_HOST}/api/v1/storage/${platform}/download/report.zip`;
}

/** Renders one platform × state page (pure, deterministic). */
export function buildMockPage(platform: MockPlatform, state: MockState): MockPage {
  const title = `Fixture session — ${platform} ${state}`;
  const html = [
    '<!doctype html>',
    '<html>',
    '  <head>',
    `    <title>${title}</title>`,
    '  </head>',
    '  <body>',
    '    <main>',
    '      <section class="chat">',
    `      ${promptMarkup(platform)}`,
    `      ${stateMarkup(platform, state)}`,
    '      </section>',
    '    </main>',
    '  </body>',
    '</html>',
  ].join('\n');
  return {
    html,
    declaredStatus:
      state === 'completed_button_zip' || state === 'completed_direct_zip'
        ? 'completed'
        : state === 'error' || state === 'login' || state === 'limit'
          ? 'needs_attention'
          : state,
    declaredZipUrl: state === 'completed_direct_zip' ? directZipUrl(platform) : null,
  };
}

export function listMockPlatforms(): MockPlatform[] {
  return [...MOCK_PLATFORMS];
}

export function listMockStates(): MockState[] {
  return [...MOCK_STATES];
}

export interface MockAgentSites {
  server: http.Server;
  /** Base URL, e.g. `http://127.0.0.1:48081`. */
  url: string;
  close: () => void;
}

/** Starts the local mock agent sites. `port: 0` picks a free port; use
 * `port: 48081` for a stable address across processes. The promise resolves
 * once the socket is listening, so the returned `url` is immediately
 * fetchable. */
export function startMockAgentSites({ port = 48081 }: { port?: number } = {}): Promise<MockAgentSites> {
  return new Promise((resolve, reject) => {
    const server = http.createServer((req, res) => {
      const url = new URL(req.url ?? '/', 'http://localhost');
      const parts = url.pathname.split('/').filter(Boolean);
      const [head, tail] = parts;
      if (head !== undefined && tail !== undefined && listMockPlatforms().includes(head as MockPlatform) && listMockStates().includes(tail as MockState)) {
        const page = buildMockPage(head as MockPlatform, tail as MockState);
        res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
        res.end(page.html);
        return;
      }
      if (head === 'zip' && tail !== undefined && tail.endsWith('.zip')) {
        res.writeHead(200, {
          'content-type': 'application/zip',
          'content-length': String(ZIP_BYTES.length),
        });
        res.end(Buffer.from(ZIP_BYTES));
        return;
      }
      if (head === 'stream') {
        res.writeHead(200, { 'content-type': 'text/event-stream' });
        let chunk = 0;
        const timer = setInterval(() => {
          chunk += 1;
          res.write(`data: chunk ${chunk}\n\n`);
          if (chunk >= 5) {
            clearInterval(timer);
            res.end();
          }
        }, 1);
        req.on('close', () => clearInterval(timer));
        return;
      }
      res.writeHead(404, { 'content-type': 'text/plain' });
      res.end('not found\n');
    });
    server.once('error', reject);
    server.listen(port, '127.0.0.1', () => {
      const address = server.address();
      const actualPort = address && typeof address === 'object' ? address.port : port;
      resolve({
        server,
        url: `http://127.0.0.1:${actualPort}`,
        close: () => {
          server.close();
          server.closeAllConnections();
        },
      });
    });
  });
}
