/**
 * braid-plugin-sdk.mjs — the M203 TypeScript plugin SDK
 * (`docs/milestones/M203.md` T1). Dependency-free ESM (node >= 18): the
 * plugin-side half of the M202 host protocol.
 *
 * The daemon (`braid-daemon` plugins host) drives every plugin child
 * over line-delimited JSON-RPC on stdio: one `initialize` handshake
 * (the SDK answers with PROTOCOL_VERSION), then one request per
 * exchange — `action.invoke`, `event`, `fetch`, `fs.write`. The SDK
 * reads requests from any async iterable/std stream, dispatches to a
 * `PluginHandler` and writes exactly one reply line per request.
 * Every failure answers as a JSON-RPC error reply — the SDK never
 * crashes the child and never writes protocol-invalid output.
 *
 * Self-test: `node braid-plugin-sdk.mjs --self-test` (the conformance
 * rig exercises dispatch + the serve loop over in-memory streams).
 */

/** The plugin protocol version this SDK speaks (T4). */
export const PROTOCOL_VERSION = 1;

/** JSON-RPC error code for a handler-level failure. */
export const HANDLER_ERROR = -32000;
/** JSON-RPC error code for an unknown method. */
export const METHOD_NOT_FOUND = -32601;
/** JSON-RPC error code for a non-JSON request line. */
export const PARSE_ERROR = -32700;

/**
 * The extension-point handler. Override only the points your manifest
 * declares; every default declines with an error reply.
 */
export class PluginHandler {
  /** Runs one declared action. Return a JSON value; throw Error to
   * answer a JSON-RPC error reply with the message. */
  // eslint-disable-next-line no-unused-vars
  async handleAction(action, arg) {
    throw new Error('this plugin does not declare actions');
  }

  /** Receives one declared event. */
  // eslint-disable-next-line no-unused-vars
  async handleEvent(event, payload) {
    throw new Error('this plugin does not receive events');
  }

  /** Answers one declared-host fetch. */
  // eslint-disable-next-line no-unused-vars
  async handleFetch(host, params) {
    throw new Error('this plugin does not fetch');
  }

  /** Answers one declared-dir write. */
  // eslint-disable-next-line no-unused-vars
  async handleWrite(path, content) {
    throw new Error('this plugin does not write');
  }
}

/** The handshake identity (from the manifest). */
export class PluginInfo {
  constructor(name, version) {
    this.name = name;
    this.version = version;
  }
}

function errorReply(id, code, message) {
  return { jsonrpc: '2.0', id, error: { code, message } };
}

function resultReply(id, value) {
  return { jsonrpc: '2.0', id, result: value };
}

/**
 * Handles one request object and returns the reply object — the
 * conformance oracle (`plugin test` and the self-test both use it).
 */
export async function dispatch(request, handler, info) {
  if (typeof request !== 'object' || request === null) {
    return errorReply(null, PARSE_ERROR, 'the request line is not valid JSON');
  }
  const id = request.id === undefined ? null : request.id;
  const method = typeof request.method === 'string' ? request.method : '';
  const params = request.params ?? {};
  try {
    switch (method) {
      case 'initialize':
        return resultReply(id, {
          protocolVersion: PROTOCOL_VERSION,
          pluginInfo: { name: info.name, version: info.version },
        });
      case 'action.invoke': {
        if (typeof params.action !== 'string') {
          return errorReply(id, HANDLER_ERROR, 'the request carries no action');
        }
        let arg = {};
        if (typeof params.arg === 'string') {
          arg = JSON.parse(params.arg);
        } else if (params.arg !== undefined) {
          arg = params.arg;
        }
        return resultReply(id, await handler.handleAction(params.action, arg));
      }
      case 'event':
        return resultReply(id, await handler.handleEvent(params.event ?? '', params.payload ?? {}));
      case 'fetch':
        return resultReply(id, await handler.handleFetch(params.host ?? '', params.params ?? {}));
      case 'fs.write':
        return resultReply(id, await handler.handleWrite(params.path ?? '', params.content ?? {}));
      default:
        return errorReply(id, METHOD_NOT_FOUND, 'the request carries an unknown method');
    }
  } catch (err) {
    return errorReply(id, HANDLER_ERROR, err instanceof Error ? err.message : String(err));
  }
}

/**
 * Serves the protocol until the input ends: one reply line per request
 * line (T1). `input` defaults to process.stdin, `output` to
 * process.stdout; any async iterable of strings works (the self-test
 * passes in-memory streams).
 */
export async function serve(handler, info, { input = process.stdin, output = process.stdout } = {}) {
  let buffer = '';
  for await (const chunk of input) {
    buffer += chunk;
    let newline = buffer.indexOf('\n');
    while (newline !== -1) {
      const line = buffer.slice(0, newline).trim();
      buffer = buffer.slice(newline + 1);
      if (line.length > 0) {
        let request;
        try {
          request = JSON.parse(line);
        } catch {
          request = line; // dispatch answers the parse error.
        }
        const reply = await dispatch(request, handler, info);
        output.write(`${JSON.stringify(reply)}\n`);
      }
      newline = buffer.indexOf('\n');
    }
  }
}

/**
 * The self-test rig: dispatch + serve over in-memory streams. Exits 0
 * and prints `self-test: ok` on success.
 */
export async function selfTest() {
  const handler = new PluginHandler();
  handler.handleAction = async (action, arg) => ({ echo: arg });
  const info = new PluginInfo('self-test', '0.0.1');

  const assert = (condition, label) => {
    if (!condition) {
      process.stdout.write(`self-test: FAILED — ${label}\n`);
      process.exit(1);
    }
  };

  const handshake = await dispatch(
    { jsonrpc: '2.0', id: 1, method: 'initialize', params: {} },
    handler,
    info,
  );
  assert(handshake.result?.protocolVersion === PROTOCOL_VERSION, 'handshake version');

  const action = await dispatch(
    { jsonrpc: '2.0', id: 2, method: 'action.invoke', params: { action: 'echo', arg: '{"x":1}' } },
    handler,
    info,
  );
  assert(action.result?.echo?.x === 1, 'action round trip');

  const unknown = await dispatch(
    { jsonrpc: '2.0', id: 3, method: 'nope', params: {} },
    handler,
    info,
  );
  assert(unknown.error?.code === METHOD_NOT_FOUND, 'unknown method');

  // The serve loop over an in-memory duplex.
  const { PassThrough } = await import('node:stream');
  const input = new PassThrough();
  const chunks = [];
  const output = new PassThrough();
  output.on('data', (chunk) => chunks.push(chunk));
  const done = serve(handler, info, { input, output });
  input.write('not json\n');
  input.write('{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}\n');
  input.end();
  await done;
  const lines = Buffer.concat(chunks).toString().trim().split('\n');
  assert(lines.length === 2, 'one reply per request line');
  assert(lines[0].includes('PARSE_ERROR') || lines[0].includes('-32700'), 'parse error reply');
  assert(lines[1].includes('protocolVersion'), 'handshake reply line');

  process.stdout.write('self-test: ok\n');
}

// The CLI entry: `node braid-plugin-sdk.mjs --self-test`.
const invokedDirectly =
  process.argv[1] && import.meta.url === new URL(`file://${process.argv[1]}`).href;
if (invokedDirectly && process.argv.includes('--self-test')) {
  selfTest();
}
