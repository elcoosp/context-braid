#!/usr/bin/env node
/**
 * H-056/H-069 (M0): fills the missing translations the extractor could not
 * know (new M0 strings + the 9 previously untranslated ids) into every locale
 * catalog. Idempotent: only writes ids whose msgstr is still empty.
 */
import fs from 'node:fs';
import path from 'node:path';

const TRANSLATIONS = {
  actionFailed: {
    de: 'Aktion fehlgeschlagen',
    es: 'Acción fallida',
    fr: "Échec de l'action",
    ja: '操作に失敗しました',
    ko: '작업 실패',
    'zh-CN': '操作失败',
  },
  dropZipPromptConcealed: {
    de: 'Verdeckte Kopie — wird in {0}s gelöscht',
    es: 'Copia oculta — se borra en {0}s',
    fr: 'Copie masquée — effacée dans {0}s',
    ja: '保護付きコピー — {0}秒後に消去されます',
    ko: '가려진 복사 — {0}초 후 지워집니다',
    'zh-CN': '隐藏副本 — {0}秒后自动清除',
  },
  dropZipNotConfigured: {
    de: 'Drop Inbox ist nicht konfiguriert',
    es: 'Drop Inbox no está configurado',
    fr: 'Drop Inbox non configuré',
    ja: 'Drop Inbox が設定されていません',
    ko: 'Drop Inbox가 설정되지 않았습니다',
    'zh-CN': 'Drop Inbox 未配置',
  },
  dropZipNotConfiguredBody: {
    de: 'Erst Application Support/ContextBraid/drop.json anlegen (repo, release_id, token).',
    es: 'Crea primero Application Support/ContextBraid/drop.json (repo, release_id, token).',
    fr: "Créez d'abord Application Support/ContextBraid/drop.json (repo, release_id, token).",
    ja: '先に Application Support/ContextBraid/drop.json を作成してください（repo, release_id, token）。',
    ko: '먼저 Application Support/ContextBraid/drop.json을 만드세요(repo, release_id, token).',
    'zh-CN': '请先创建 Application Support/ContextBraid/drop.json（repo、release_id、token）。',
  },
  dropZipTokenRefused: {
    de: 'Token abgelehnt',
    es: 'Token rechazado',
    fr: 'Jeton refusé',
    ja: 'トークンを拒否しました',
    ko: '토큰이 거부되었습니다',
    'zh-CN': '已拒绝该令牌',
  },
  'J9_E9D': {
    de: 'Warnungen & fertige ZIPs',
    es: 'Alertas y ZIPs listos',
    fr: 'Alertes & ZIP prêts',
    ja: 'アラートと準備完了のZIP',
    ko: '알림 및 준비된 ZIP',
    'zh-CN': '提醒与就绪 ZIP',
  },
  '_EYfiL': {
    de: 'HEAD-Commit-SHA kopieren ({0})',
    es: 'Copiar SHA del commit HEAD ({0})',
    fr: 'Copier le SHA du commit HEAD ({0})',
    ja: 'HEADコミットSHAをコピー（{0}）',
    ko: 'HEAD 커밋 SHA 복사({0})',
    'zh-CN': '复制 HEAD 提交 SHA（{0}）',
  },
  'wmVzS_': {
    de: 'Extension-ID konfigurieren',
    es: 'Configurar ID de extensión',
    fr: "Configurer l'ID d'extension",
    ja: '拡張機能IDを設定',
    ko: '확장 ID 설정',
    'zh-CN': '配置扩展 ID',
  },
  'UsyU-l': {
    de: 'Git & GitHub',
    es: 'Git y GitHub',
    fr: 'Git & GitHub',
    ja: 'Git と GitHub',
    ko: 'Git 및 GitHub',
    'zh-CN': 'Git 与 GitHub',
  },
  'IJOMB_': {
    de: 'Detailbereich ausblenden',
    es: 'Ocultar panel de detalle',
    fr: 'Masquer le volet de détail',
    ja: '詳細ペインを隠す',
    ko: '상세 패널 숨기기',
    'zh-CN': '隐藏详情面板',
  },
  '4AKv0-': {
    de: 'Letzte Aktivität',
    es: 'Última actividad',
    fr: 'Dernière activité',
    ja: '最終アクティビティ',
    ko: '마지막 활동',
    'zh-CN': '最近活动',
  },
  '6fzWH-': {
    de: 'Repo-Alarme stummschalten ({muteMinutes}m)',
    es: 'Silenciar alertas del repo ({muteMinutes}m)',
    fr: 'Muter les alertes du dépôt ({muteMinutes}m)',
    ja: 'リポジトリアラートをミュート（{muteMinutes}分）',
    ko: '저장소 알림 음소거({muteMinutes}분)',
    'zh-CN': '静音仓库提醒（{muteMinutes}分钟）',
  },
  'so-RxJ': {
    de: 'Kürzlich gemergte PRs',
    es: 'PRs fusionados recientemente',
    fr: 'PRs récemment fusionnées',
    ja: '最近マージされたPR',
    ko: '최근 병합된 PR',
    'zh-CN': '最近合并的 PR',
  },
  'Q_agIs': {
    de: 'Extension wird registriert…',
    es: 'Registrando extensión…',
    fr: "Enregistrement de l'extension…",
    ja: '拡張機能を登録中…',
    ko: '확장 등록 중…',
    'zh-CN': '正在注册扩展…',
  },
};

const localesDir = path.join(process.cwd(), 'src', 'locales');
const locales = fs.readdirSync(localesDir).filter((d) => d !== 'en');
let missingAfter = 0;
for (const locale of locales) {
  const poPath = path.join(localesDir, locale, 'messages.po');
  let po = fs.readFileSync(poPath, 'utf8');
  for (const [id, byLocale] of Object.entries(TRANSLATIONS)) {
    const text = byLocale[locale] ?? byLocale.en;
    const re = new RegExp(`(msgid "${id}"\\nmsgstr )""`);
    po = po.replace(re, `$1"${text.replaceAll('"', '\\"')}"`);
  }
  fs.writeFileSync(poPath, po);
  const still = (po.match(/msgid "[^"]+"\nmsgstr ""/g) ?? []).filter(
    (m) => !m.includes('msgid ""'),
  ).length;
  missingAfter += still;
  console.log(`${locale}: ${still} untranslated remaining`);
}
process.exit(missingAfter === 0 ? 0 : 1);
