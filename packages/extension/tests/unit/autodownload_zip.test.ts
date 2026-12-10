import { describe, expect, it, vi } from 'vitest';
import { loadBundledAdaptersData } from '@context-braid/adapters/bundled-data';
import { parseHTML } from 'linkedom';
import {
  findZipDownloadTargets,
  isDirectZipDownloadUrl,
  validateZipDownloadPayload,
} from '../../src/core/extractor';
import { adapterGenerationRequest } from '../../src/core/adapter_extraction';

describe('TDD Auto-Downloader ZIP — Reproduction du faux ZIP HTML 18ko', () => {
  it('rejette les liens sandbox internes /home/z/.../*.zip comme URL de téléchargement direct', () => {
    const { document } = parseHTML(`
      <!doctype html>
      <html>
        <body>
          <main>
            <div data-user-bubble="true">Deliver ship.toml AND THE ZIP.</div>
            <div data-scope-id="turn">
              <a href="https://z.ai" data-sandbox-file="download/glyim-m4-oracles-m5-phase-extract.zip">
                glyim-m4-oracles-m5-phase-extract.zip
              </a>
            </div>
            <ul>
              <li class="group/item">
                <span>glyim-m4-oracles-m5-phase-extract</span>
                <span>· zip</span>
                <button title="Download file">Download</button>
              </li>
            </ul>
          </main>
        </body>
      </html>
    `);

    const targets = findZipDownloadTargets(document as unknown as Document);
    // Aucune cible ne doit exposer l'URL SPA interne /home/z/... comme URL HTTP téléchargeable directement
    for (const t of targets) {
      if (t.url) {
        expect(isDirectZipDownloadUrl(t.url)).toBe(false);
      }
    }
    // Le bouton de téléchargement de la liste `· zip` doit bien être conservé comme cible DOM
    expect(targets.some((t) => t.url === '' && t.element.tagName === 'BUTTON')).toBe(true);
  });

  it('rejette une réponse HTTP HTML SPA (18392 octets <!doctype html>) et accepte un vrai binaire ZIP (PK\\x03\\x04)', () => {
    const htmlSpaResponse = new TextEncoder().encode(
      '<!doctype html>\n<html lang="en">\n\t<head>\n\t\t<meta charset="utf-8" />',
    );
    const fakeCheck = validateZipDownloadPayload({
      url: 'https://z.ai',
      mime: 'text/html; charset=utf-8',
      firstBytes: htmlSpaResponse,
    });
    expect(fakeCheck.valid).toBe(false);
    expect(fakeCheck.reason).toContain('html');

    const realZipBytes = new Uint8Array([0x50, 0x4b, 0x03, 0x04, 0x14, 0x00, 0x00, 0x00]);
    const validCheck = validateZipDownloadPayload({
      url: 'https://chatglm.cn',
      mime: 'application/zip',
      firstBytes: realZipBytes,
    });
    expect(validCheck.valid).toBe(true);
  });
});


const bundledAdapters = loadBundledAdaptersData();

describe('Network Turn Detection — adapter-declared generation markers (M36 T1)', () => {
  const adaptersById = new Map(bundledAdapters.map((a) => [a.id, a]));
  const generationFor = (platform: string, method: string, url: string): boolean =>
    adapterGenerationRequest(adaptersById.get(platform) ?? null, method, url);

  it('detects the generation streams of Google AI Mode, Qwen, Z.ai, Gemini and DeepSeek without the DOM', () => {
    const googleUrl = ['https', ':', '//', 'www', '.google.com', '/async/folif?yv=3&lns_mode=cvst'].join('');
    const qwenUrl = ['https', ':', '//', 'chat', '.qwen.ai', '/api/v2/chat/completions?chat_id=123'].join('');
    const zaiUrl = ['https', ':', '//', 'chat', '.z.ai', '/api/chat/completions'].join('');
    const geminiUrl = ['https', ':', '//', 'gemini', '.google.com', '/_BardStream/StreamGenerate?bl=x'].join('');
    const deepseekUrl = ['https', ':', '//', 'chat', '.deepseek.com', '/api/v0/chat/completion?x=1'].join('');

    expect(generationFor('google', 'GET', googleUrl)).toBe(true);
    expect(generationFor('qwen', 'POST', qwenUrl)).toBe(true);
    expect(generationFor('zai', 'POST', zaiUrl)).toBe(true);
    expect(generationFor('gemini', 'POST', geminiUrl)).toBe(true);
    expect(generationFor('deepseek', 'POST', deepseekUrl)).toBe(true);
  });

  it('never treats scan-only or mismatched-method requests as generation', () => {
    const pollingUrl = ['https', ':', '//', 'chat', '.z.ai', '/api/v1/storage/chats/123/files/by-message'].join('');
    expect(generationFor('zai', 'GET', pollingUrl)).toBe(false);
    expect(generationFor('qwen', 'GET', 'https://chat.qwen.ai/api/v2/chat/completions')).toBe(false);
    expect(generationFor('zai', 'POST', 'https://chat.z.ai/api/other')).toBe(false);
    expect(generationFor('deepseek', 'GET', 'https://example.com/api/chat/completion')).toBe(false);
  });
});

