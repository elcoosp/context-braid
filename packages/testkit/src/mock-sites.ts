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
  'codex',
  'jules',
  'devin',
  'github-copilot',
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
  // M43 T2 (`docs/milestones/M43.md`): the long-running coding-agent task
  // states, rendered by the wave-3 adapters' `task` surface.
  'task_queued',
  'task_running',
  'task_waiting_review',
  'task_pr_opened',
  'task_failed',
] as const;

export type MockPlatform = (typeof MOCK_PLATFORMS)[number];
export type MockState = (typeof MOCK_STATES)[number];

/** The canonical repo/branch/PR references the task fixtures declare
 * (ground truth for the M43 A2 repo-matching pin). */
export const MOCK_TASK_REPO = 'acme/widgets';
export const MOCK_TASK_BRANCH = 'copilot/fix-42';
export const MOCK_TASK_PR_URL = 'https://github.com/acme/widgets/pull/42';
/** The task id the task-fixture URLs carry (`/tasks/42`). */
export const MOCK_TASK_ID = '42';

export interface MockPage {
  html: string;
  /** The status the page DOM represents — ground truth for the fixture manifest. */
  declaredStatus: 'idle' | 'working' | 'needs_attention' | 'completed';
  /** The direct-download URL the page exposes, if any (canonical mock host). */
  declaredZipUrl: string | null;
  /** M43: the task profile the page DOM represents, for task states. */
  declaredTask: {
    phase: 'queued' | 'running' | 'waiting_review' | 'pr_opened' | 'failed';
    taskId: string;
    repoRef: string;
    branch: string;
    prUrl: string | null;
    progress: string;
  } | null;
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
    case 'codex':
    case 'jules':
    case 'devin':
    case 'github-copilot':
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
    default:
      return taskStateMarkup(state as TaskMockState);
  }
}

/** The M43 task states and their lifecycle phase (mock ground truth). */
export const TASK_MOCK_STATES = [
  'task_queued',
  'task_running',
  'task_waiting_review',
  'task_pr_opened',
  'task_failed',
] as const;

export type TaskMockState = (typeof TASK_MOCK_STATES)[number];

/** The lifecycle phase each task mock state declares. */
export const TASK_STATE_PHASE: Record<TaskMockState, 'queued' | 'running' | 'waiting_review' | 'pr_opened' | 'failed'> = {
  task_queued: 'queued',
  task_running: 'running',
  task_waiting_review: 'waiting_review',
  task_pr_opened: 'pr_opened',
  task_failed: 'failed',
};

/** The generic wire status each task state carries (the dashboard baseline:
 * review/failed are attention, the opened PR is completion). */
export const TASK_STATE_STATUS: Record<TaskMockState, 'idle' | 'working' | 'needs_attention' | 'completed'> = {
  task_queued: 'working',
  task_running: 'working',
  task_waiting_review: 'needs_attention',
  task_pr_opened: 'completed',
  task_failed: 'needs_attention',
};

/** The human label the task page title carries (the M43 T4 poll markers
 * read exactly these substrings off the fetched `<title>`). */
const TASK_STATE_TITLE: Record<TaskMockState, string> = {
  task_queued: 'queued',
  task_running: 'running',
  task_waiting_review: 'waiting review',
  task_pr_opened: 'pr opened',
  task_failed: 'failed',
};

/** The task progress line per state (M43 T2: extractable progress text). */
const TASK_STATE_PROGRESS: Record<TaskMockState, string> = {
  task_queued: 'Step 1 of 7 — waiting for capacity',
  task_running: 'Step 3 of 7 — running tests',
  task_waiting_review: 'Step 7 of 7 — waiting for your review',
  task_pr_opened: 'Done — pull request opened',
  task_failed: 'Failed — environment setup error',
};

/** The mock body of one coding-agent task page (M43 T2): the declarative
 * `task` surface's DOM contract — state container, repo/branch hints, the
 * PR deep link (review/completion only) and the progress line. */
function taskStateMarkup(state: TaskMockState): string {
  const phase = TASK_STATE_PHASE[state];
  const prLink =
    phase === 'waiting_review' || phase === 'pr_opened'
      ? `\n        <a data-task-pr href="${MOCK_TASK_PR_URL}">Review pull request #42</a>`
      : '';
  return [
    `<section class="task" data-task-state="${phase}">`,
    `        <header>`,
    `          <span data-task-repo="${MOCK_TASK_REPO}">${MOCK_TASK_REPO}</span>`,
    `          <span data-task-branch="${MOCK_TASK_BRANCH}">${MOCK_TASK_BRANCH}</span>`,
    `        </header>`,
    `        <span data-task-progress="">${TASK_STATE_PROGRESS[state]}</span>${prLink}`,
    `      </section>`,
  ].join('\n      ');
}

/** The canonical direct-download URL for a platform (rewritten to the
 * stable mock host by the capture tool, kept stable across ports). */
export function directZipUrl(platform: MockPlatform): string {
  return `https://${MOCK_ZIP_HOST}/api/v1/storage/${platform}/download/report.zip`;
}

/**
 * The shared composer DOM every mock platform renders (M146 T1,
 * `docs/milestones/M146.md`): the delivery target the adapters'
 * `composer` capability declares (`#mock-composer`), the optional file
 * input (`#mock-file-input`) and the send button (`#mock-send-button`)
 * the delivery engine must never touch (A2: nothing is sent without the
 * user pressing send — the conformance tests pin the button's state).
 */
export const MOCK_COMPOSER_SELECTORS = {
  input: '#mock-composer',
  fileInput: '#mock-file-input',
  sendButton: '#mock-send-button',
} as const;

function composerMarkup(): string {
  return [
    '      <div class="composer-zone">',
    `        <textarea id="mock-composer" data-testid="composer" rows="4" placeholder="Ask anything"></textarea>`,
    '        <input id="mock-file-input" data-testid="composer-file-input" type="file" multiple />',
    '        <button id="mock-send-button" data-testid="composer-send" type="button">Send</button>',
    '      </div>',
  ].join('\n');
}

/** Renders one platform × state page (pure, deterministic). */
export function buildMockPage(platform: MockPlatform, state: MockState): MockPage {
  const isTaskState = (TASK_MOCK_STATES as readonly string[]).includes(state);
  const title = isTaskState
    ? `Task ${MOCK_TASK_ID} — ${TASK_STATE_TITLE[state as TaskMockState]} — ${platform}`
    : `Fixture session — ${platform} ${state}`;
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
    `      ${composerMarkup()}`,
    '      </section>',
    '    </main>',
    '  </body>',
    '</html>',
  ].join('\n');
  const chatStatus =
    state === 'completed_button_zip' || state === 'completed_direct_zip'
      ? ('completed' as const)
      : state === 'error' || state === 'login' || state === 'limit'
        ? ('needs_attention' as const)
        : (state === 'idle' || state === 'working' || state === 'needs_attention')
          ? (state as 'idle' | 'working' | 'needs_attention')
          : null;
  const declaredStatus: 'idle' | 'working' | 'needs_attention' | 'completed' = isTaskState
    ? TASK_STATE_STATUS[state as TaskMockState]
    : (chatStatus ?? 'idle');
  return {
    html,
    declaredStatus,
    declaredZipUrl: state === 'completed_direct_zip' ? directZipUrl(platform) : null,
    declaredTask: isTaskState
      ? {
          phase: TASK_STATE_PHASE[state as TaskMockState],
          taskId: MOCK_TASK_ID,
          repoRef: MOCK_TASK_REPO,
          branch: MOCK_TASK_BRANCH,
          prUrl:
            TASK_STATE_PHASE[state as TaskMockState] === 'waiting_review' ||
            TASK_STATE_PHASE[state as TaskMockState] === 'pr_opened'
              ? MOCK_TASK_PR_URL
              : null,
          progress: TASK_STATE_PROGRESS[state as TaskMockState],
        }
      : null,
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
