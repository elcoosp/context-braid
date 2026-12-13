#!/usr/bin/env node
/**
 * Adds the M103/M103→M105 wizard + workflow-command message ids to every
 * raycast locale catalog (INV-07: every user-visible string localized in
 * all 7 locales; `i18n:check` fails on empty msgstr). Idempotent: entries
 * that already exist in a catalog are skipped.
 *
 * Run from the repository root:  node scripts/add-milestone-locales.mjs
 */
import fs from "node:fs";
import path from "node:path";

const RAYCAST = path.resolve(import.meta.dirname, "..", "packages", "raycast", "src", "locales");
const LOCALES = ["en", "de", "es", "fr", "ja", "ko", "zh-CN"];

// id: [en, de, es, fr, ja, ko, zh-CN]
const STRINGS = {
  doctorReportEmpty: [
    "doctor output is empty", "Doctor-Ausgabe ist leer", "La salida del doctor está vacía",
    "la sortie du doctor est vide", "doctor の出力が空です", "doctor 출력이 비어 있습니다", "doctor 输出为空",
  ],
  doctorReportTooLarge: [
    "doctor output is too large", "Doctor-Ausgabe ist zu groß", "La salida del doctor es demasiado grande",
    "la sortie du doctor est trop volumineuse", "doctor の出力が大きすぎます", "doctor 출력이 너무 큽니다", "doctor 输出过大",
  ],
  doctorReportNotJson: [
    "doctor output is not JSON", "Doctor-Ausgabe ist kein JSON", "La salida del doctor no es JSON",
    "la sortie du doctor n'est pas du JSON", "doctor の出力が JSON ではありません", "doctor 출력이 JSON이 아닙니다", "doctor 输出不是 JSON",
  ],
  doctorReportNotArray: [
    "doctor output is not a check array", "Doctor-Ausgabe ist kein Prüffeld", "La salida del doctor no es una lista de comprobaciones",
    "la sortie du doctor n'est pas une liste de vérifications", "doctor の出力がチェック配列ではありません", "doctor 출력이 검사 배열이 아닙니다", "doctor 输出不是检查数组",
  ],
  doctorReportEntry: [
    "doctor output has a malformed check entry", "Doctor-Ausgabe enthält einen fehlerhaften Prüfeintrag", "La salida del doctor tiene una comprobación mal formada",
    "la sortie du doctor contient une vérification mal formée", "doctor の出力に不正なチェック項目があります", "doctor 출력에 잘못된 검사 항목이 있습니다", "doctor 输出包含格式错误的检查项",
  ],
  doctorReportStatus: [
    "doctor check has an unknown status", "Doctor-Prüfung hat einen unbekannten Status", "Una comprobación del doctor tiene un estado desconocido",
    "une vérification du doctor a un statut inconnu", "doctor のチェックに不明なステータスがあります", "doctor 검사에 알 수 없는 상태가 있습니다", "doctor 检查包含未知状态",
  ],
  doctorReportId: [
    "doctor check is missing its id", "Doctor-Prüfung ohne Kennung", "Una comprobación del doctor carece de id",
    "une vérification du doctor n'a pas d'identifiant", "doctor のチェックに ID がありません", "doctor 검사에 식별자가 없습니다", "doctor 检查缺少 id",
  ],
  wizardSkipped: [
    "skipped by the user", "vom Benutzer übersprungen", "omitido por el usuario",
    "ignoré par l'utilisateur", "ユーザーがスキップしました", "사용자가 건너뜀", "用户已跳过",
  ],
  wizardNoRepos: [
    "no repositories discovered yet", "noch keine Repositories gefunden", "aún no se han descubierto repositorios",
    "aucun dépôt découvert pour l'instant", "リポジトリがまだ見つかっていません", "아직 발견된 저장소가 없습니다", "尚未发现任何仓库",
  ],
  wizardReposFound: [
    "repositories discovered", "Repositories gefunden", "repositorios descubiertos",
    "dépôts découverts", "リポジトリを検出しました", "저장소를 발견했습니다", "已发现仓库",
  ],
  wizardTestNotified: [
    "test notification shown", "Testbenachrichtigung angezeigt", "notificación de prueba mostrada",
    "notification de test affichée", "テスト通知を表示しました", "테스트 알림을 표시했습니다", "已显示测试通知",
  ],
  wizardDoctorGreen: [
    "doctor is green", "Doctor ist grün", "el doctor está en verde",
    "le doctor est au vert", "doctor は正常です", "doctor가 정상입니다", "doctor 检查全部通过",
  ],
  wizardStepEngineTitle: [
    "Install & update engine", "Installation & Aktualisierung der Engine", "Instalación y motor de actualización",
    "Installation et moteur de mise à jour", "インストールと更新エンジン", "설치 및 업데이트 엔진", "安装与更新引擎",
  ],
  wizardStepEngineSubtitle: [
    "Verifies the daemon is alive and the update self-check passes", "Prüft, ob der Daemon lebt und die Update-Selbstprüfung besteht", "Verifica que el daemon está vivo y que la autocomprobación de actualización pasa",
    "Vérifie que le daemon est vivant et que l'auto-contrôle de mise à jour passe", "デーモンの生存と更新セルフチェックの合格を確認します", "데몬이 살아 있고 업데이트 자체 점검을 통과하는지 확인합니다", "检查守护进程存活且更新自检通过",
  ],
  wizardStepRepoRootsTitle: [
    "Choose repository roots", "Repository-Stammverzeichnisse wählen", "Elegir raíces de repositorios",
    "Choisir les racines de dépôts", "リポジトリのルートを選択", "저장소 루트 선택", "选择仓库根目录",
  ],
  wizardStepRepoRootsSubtitle: [
    "Lists the repositories discovered under your configured roots", "Listet die unter Ihren Stammverzeichnissen gefundenen Repositories auf", "Lista los repositorios descubiertos bajo tus raíces configuradas",
    "Liste les dépôts découverts sous vos racines configurées", "設定したルート配下で検出されたリポジトリを一覧表示します", "구성한 루트 아래에서 발견된 저장소를 나열합니다", "列出在配置的根目录下发现的仓库",
  ],
  wizardStepPairBrowsersTitle: [
    "Pair browsers", "Browser koppeln", "Emparejar navegadores",
    "Associer les navigateurs", "ブラウザをペアリング", "브라우저 페어링", "配对浏览器",
  ],
  wizardStepPairBrowsersSubtitle: [
    "Checks the native-messaging manifests for your installed browsers", "Prüft die Native-Messaging-Manifeste Ihrer installierten Browser", "Comprueba los manifiestos de mensajería nativa de tus navegadores instalados",
    "Vérifie les manifestes de messagerie native de vos navigateurs installés", "インストール済みブラウザのネイティブメッセージングマニフェストを確認します", "설치된 브라우저의 네이티브 메시징 매니페스트를 확인합니다", "检查已安装浏览器的原生消息清单",
  ],
  wizardStepEnablePlatformsTitle: [
    "Enable platforms", "Plattformen aktivieren", "Habilitar plataformas",
    "Activer les plateformes", "プラットフォームを有効化", "플랫폼 활성화", "启用平台",
  ],
  wizardStepEnablePlatformsSubtitle: [
    "Reviews the sensing preferences synced with the daemon", "Prüft die mit dem Daemon synchronisierten Erkennungseinstellungen", "Revisa las preferencias de detección sincronizadas con el daemon",
    "Vérifie les préférences de détection synchronisées avec le daemon", "デーモンと同期される検知設定を確認します", "데몬과 동기화되는 감지 설정을 검토합니다", "检查与守护进程同步的感知偏好设置",
  ],
  wizardStepPermissionsTitle: [
    "Grant permissions", "Berechtigungen erteilen", "Conceder permisos",
    "Accorder les autorisations", "権限を許可", "권한 부여", "授予权限",
  ],
  wizardStepPermissionsSubtitle: [
    "Checks the private run directory and macOS permissions", "Prüft das private Laufzeitverzeichnis und die macOS-Berechtigungen", "Comprueba el directorio privado de ejecución y los permisos de macOS",
    "Vérifie le répertoire d'exécution privé et les autorisations macOS", "プライベート実行ディレクトリと macOS の権限を確認します", "개인 실행 디렉터리와 macOS 권한을 확인합니다", "检查私有运行目录与 macOS 权限",
  ],
  wizardStepTestNotificationTitle: [
    "Send a test notification", "Testbenachrichtigung senden", "Enviar una notificación de prueba",
    "Envoyer une notification de test", "テスト通知を送信", "테스트 알림 보내기", "发送测试通知",
  ],
  wizardStepTestNotificationSubtitle: [
    "Shows a test alert so you recognize ContextBraid's notifications", "Zeigt eine Testwarnung, damit Sie ContextBraids Benachrichtigungen erkennen", "Muestra una alerta de prueba para que reconozcas las notificaciones de ContextBraid",
    "Affiche une alerte de test pour reconnaître les notifications de ContextBraid", "ContextBraid の通知を認識できるようテストアラートを表示します", "ContextBraid 알림을 알아볼 수 있도록 테스트 경고를 표시합니다", "显示测试提醒，帮助你识别 ContextBraid 的通知",
  ],
  wizardStepFinalHealthTitle: [
    "Final health check", "Abschließender Gesundheitscheck", "Comprobación final de salud",
    "Contrôle de santé final", "最終ヘルスチェック", "최종 상태 점검", "最终健康检查",
  ],
  wizardStepFinalHealthSubtitle: [
    "Runs the full doctor and requires zero failures", "Führt den vollständigen Doctor aus und verlangt null Fehler", "Ejecuta el doctor completo y exige cero fallos",
    "Exécute le doctor complet et exige zéro échec", "doctor の完全実行で失敗ゼロを要求します", "전체 doctor를 실행하고 실패 0을 요구합니다", "运行完整 doctor 并要求零失败",
  ],
  wizardStatusPass: [
    "Done", "Erledigt", "Hecho", "Terminé", "完了", "완료", "已完成",
  ],
  wizardStatusFail: [
    "Needs attention", "Braucht Aufmerksamkeit", "Necesita atención", "Nécessite votre attention", "要対応", "주의 필요", "需要处理",
  ],
  wizardStatusSkip: [
    "Skipped", "Übersprungen", "Omitido", "Ignoré", "スキップ済み", "건너뜀", "已跳过",
  ],
  wizardStatusPending: [
    "Not run yet", "Noch nicht ausgeführt", "Aún no ejecutado", "Pas encore exécuté", "未実行", "아직 실행하지 않음", "尚未运行",
  ],
  wizardOverallGreen: [
    "Setup complete — doctor is green", "Einrichtung abgeschlossen — Doctor ist grün", "Configuración completa — el doctor está en verde",
    "Configuration terminée — le doctor est au vert", "セットアップ完了 — doctor は正常です", "설정 완료 — doctor가 정상입니다", "设置完成 — doctor 全部通过",
  ],
  wizardOverallAttention: [
    "Setup incomplete — steps skipped or pending", "Einrichtung unvollständig — Schritte übersprungen oder offen", "Configuración incompleta — pasos omitidos o pendientes",
    "Configuration incomplète — étapes ignorées ou en attente", "セットアップ未完了 — ステップがスキップまたは未実行です", "설정 미완료 — 단계가 건너뛰어졌거나 대기 중입니다", "设置未完成 — 有步骤被跳过或待运行",
  ],
  wizardOverallBlocked: [
    "Setup blocked — fix the failing steps", "Einrichtung blockiert — fehlgeschlagene Schritte beheben", "Configuración bloqueada — corrige los pasos con fallo",
    "Configuration bloquée — corrigez les étapes en échec", "セットアップがブロック中 — 失敗したステップを修正してください", "설정 차단됨 — 실패한 단계를 수정하세요", "设置被阻塞 — 请修复失败的步骤",
  ],
  wizardActionRunStep: [
    "Run Step", "Schritt ausführen", "Ejecutar paso", "Exécuter l'étape", "ステップを実行", "단계 실행", "运行该步骤",
  ],
  wizardActionRerunStep: [
    "Re-run Step", "Schritt erneut ausführen", "Reejecutar paso", "Réexécuter l'étape", "ステップを再実行", "단계 재실행", "重新运行该步骤",
  ],
  doctorSummaryPassed: [
    "passed", "bestanden", "superadas", "réussies", "合格", "통과", "项通过",
  ],
  doctorSummaryWarned: [
    "warnings", "Warnungen", "advertencias", "avertissements", "警告", "경고", "项警告",
  ],
  doctorSummaryFailed: [
    "failures", "Fehler", "fallos", "échecs", "失敗", "실패", "项失败",
  ],
  doctorSummarySkipped: [
    "skipped", "übersprungen", "omitidas", "ignorées", "スキップ", "건너뜀", "项跳过",
  ],
  doctorSummaryChecks: [
    "checks", "Prüfungen", "comprobaciones", "vérifications", "チェック", "검사", "项检查",
  ],
  wizardTestToastTitle: [
    "ContextBraid is watching your agents", "ContextBraid beobachtet Ihre Agents", "ContextBraid vigila tus agentes",
    "ContextBraid surveille vos agents", "ContextBraid がエージェントを監視しています", "ContextBraid가 에이전트를 감시하고 있습니다", "ContextBraid 正在关注你的智能体",
  ],
  wizardTestToastMessage: [
    "This is what an agent alert looks like", "So sieht eine Agent-Warnung aus", "Así es una alerta de agente",
    "Voici à quoi ressemble une alerte d'agent", "エージェントのアラートはこのように表示されます", "에이전트 경고는 이렇게 표시됩니다", "这就是智能体提醒的样子",
  ],
  wizardStepFailedToast: [
    "Step needs attention", "Schritt braucht Aufmerksamkeit", "El paso necesita atención",
    "L'étape nécessite votre attention", "ステップに対応が必要です", "단계에 주의가 필요합니다", "该步骤需要处理",
  ],
  wizardStepSkippedToast: [
    "Step skipped", "Schritt übersprungen", "Paso omitido", "Étape ignorée", "ステップをスキップしました", "단계를 건너뛰었습니다", "已跳过该步骤",
  ],
  wizardStepCrashedToast: [
    "Step crashed", "Schritt abgestürzt", "El paso falló", "L'étape a planté", "ステップがクラッシュしました", "단계가 중단되었습니다", "步骤崩溃",
  ],
  wizardFixRerunToast: [
    "Doctor fix pass done — failed steps re-run", "Doctor-Korrekturdurchlauf fertig — fehlgeschlagene Schritte erneut ausgeführt", "Pase de corrección del doctor completado — pasos con fallo reejecutados",
    "Passe de correction du doctor terminée — étapes en échec réexécutées", "doctor の修正パス完了 — 失敗したステップを再実行しました", "doctor 수정 완료 — 실패한 단계를 다시 실행했습니다", "doctor 修复完成 — 已重新运行失败步骤",
  ],
  wizardFixFailedToast: [
    "Doctor --fix failed", "Doctor --fix fehlgeschlagen", "El doctor --fix falló",
    "Échec du doctor --fix", "doctor --fix が失敗しました", "doctor --fix가 실패했습니다", "doctor --fix 失败",
  ],
  wizardResetToast: [
    "Wizard reset", "Assistent zurückgesetzt", "Asistente reiniciado", "Assistant réinitialisé", "ウィザードをリセットしました", "마법사를 초기화했습니다", "向导已重置",
  ],
  wizardSearchPlaceholder: [
    "Filter setup steps", "Einrichtungsschritte filtern", "Filtrar pasos de configuración",
    "Filtrer les étapes de configuration", "セットアップのステップを絞り込み", "설정 단계 필터링", "筛选设置步骤",
  ],
  wizardNoEvidence: [
    "No evidence yet — run the step", "Noch keine Evidenz — Schritt ausführen", "Aún sin evidencia — ejecuta el paso",
    "Pas encore de preuve — exécutez l'étape", "エビデンスなし — ステップを実行してください", "증거 없음 — 단계를 실행하세요", "暂无证据 — 请运行该步骤",
  ],
  wizardActionSkipStep: [
    "Skip Step", "Schritt überspringen", "Omitir paso", "Ignorer l'étape", "ステップをスキップ", "단계 건너뛰기", "跳过该步骤",
  ],
  wizardActionFix: [
    "Fix Problems (doctor --fix)", "Probleme beheben (doctor --fix)", "Corregir problemas (doctor --fix)",
    "Corriger les problèmes (doctor --fix)", "問題を修正 (doctor --fix)", "문제 수정 (doctor --fix)", "修复问题（doctor --fix）",
  ],
  wizardActionReset: [
    "Reset Wizard", "Assistent zurücksetzen", "Reiniciar asistente", "Réinitialiser l'assistant", "ウィザードをリセット", "마법사 초기화", "重置向导",
  ],
  inboxReasonNeedsAttention: [
    "Needs help", "Braucht Hilfe", "Necesita ayuda", "A besoin d'aide", "助けが必要", "도움 필요", "需要帮助",
  ],
  inboxReasonZipReady: [
    "ZIP ready", "ZIP bereit", "ZIP listo", "ZIP prêt", "ZIP 準備完了", "ZIP 준비됨", "ZIP 已就绪",
  ],
  inboxReasonProjectAlert: [
    "Repo alert", "Repo-Warnung", "Alerta de repositorio", "Alerte de dépôt", "リポジトリの警告", "저장소 경고", "仓库提醒",
  ],
  pinCandidateNoMatch: [
    "No automatic signals — pin to teach the matcher", "Keine automatischen Signale — pinnen, um den Matcher zu lehren", "Sin señales automáticas — fija para enseñar al emparejador",
    "Aucun signal automatique — épinglez pour apprendre au correspondant", "自動シグナルなし — ピン留めしてマッチャーを学習させます", "자동 신호 없음 — 고정하여 매처를 학습시킵니다", "无自动信号 — 固定以训练匹配器",
  ],
  pinCandidateMatchedOn: [
    "Matched on {fields} · score {score}", "Übereinstimmung über {fields} · Wertung {score}", "Coincidencia por {fields} · puntuación {score}",
    "Correspondance via {fields} · score {score}", "{fields} で一致 · スコア {score}", "{fields} 일치 · 점수 {score}", "匹配于 {fields} · 分数 {score}",
  ],
  sessionKindWeb: [
    "Web agent", "Web-Agent", "Agente web", "Agent web", "Web エージェント", "웹 에이전트", "Web 智能体",
  ],
  sessionKindCli: [
    "CLI agent", "CLI-Agent", "Agente CLI", "Agent CLI", "CLI エージェント", "CLI 에이전트", "CLI 智能体",
  ],
  sessionKindEditor: [
    "Editor agent", "Editor-Agent", "Agente de editor", "Agent éditeur", "エディタエージェント", "에디터 에이전트", "编辑器智能体",
  ],
  sessionAgeNow: [
    "just now", "gerade eben", "justo ahora", "à l'instant", "たった今", "방금 전", "刚刚",
  ],
  sessionAgeMinutes: [
    "{minutes} min ago", "vor {minutes} Min.", "hace {minutes} min", "il y a {minutes} min", "{minutes} 分前", "{minutes}분 전", "{minutes} 分钟前",
  ],
  sessionRepoUnknown: [
    "unmatched", "nicht zugeordnet", "sin asignar", "non associé", "未割り当て", "미매칭", "未匹配",
  ],
  sessionTurns: [
    "turns", "Züge", "turnos", "tours", "ターン", "턴", "轮对话",
  ],
  inboxSearchPlaceholder: [
    "Filter the attention queue", "Warteschlange filtern", "Filtrar la cola de atención",
    "Filtrer la file d'attention", "注意キューを絞り込み", "주의 대기열 필터링", "筛选关注队列",
  ],
  inboxSectionTitle: [
    "Waiting for you", "Warten auf Sie", "Esperándote", "En attente de vous", "あなたの対応待ち", "사용자 대기 중", "等待你处理",
  ],
  inboxEmpty: [
    "Nothing needs you", "Nichts erfordert Sie", "Nada requiere tu atención", "Rien ne requiert votre attention", "対応が必要なものはありません", "주의가 필요한 항목이 없습니다", "没有需要你处理的事项",
  ],
  inboxEmptyHint: [
    "Agent alerts arrive here — acknowledge or snooze them", "Agent-Warnungen erscheinen hier — bestätigen oder schlummern Sie sie", "Las alertas de agentes llegan aquí — reconócelas o pospónelas",
    "Les alertes d'agents arrivent ici — accusez ou reportez", "エージェントのアラートがここに届きます — 確認またはスヌーズしてください", "에이전트 경고가 여기에 표시됩니다 — 확인하거나 스누즈하세요", "智能体提醒会出现在这里 — 可确认或稍后提醒",
  ],
  inboxActionAck: [
    "Acknowledge", "Bestätigen", "Reconocer", "Accuser réception", "確認", "확인", "确认",
  ],
  inboxAckedToast: [
    "Acknowledged — same state stays quiet", "Bestätigt — derselbe Zustand bleibt still", "Reconocido — el mismo estado permanece silencioso",
    "Acquitté — le même état reste silencieux", "確認済み — 同じ状態では再通知しません", "확인됨 — 같은 상태는 조용히 유지됩니다", "已确认 — 相同状态不再提醒",
  ],
  inboxActionSnooze: [
    "Snooze Repo 30m (mute)", "Repo 30 Min. schlummern (stumm)", "Posponer repositorio 30 min (silenciar)",
    "Reporter le dépôt 30 min (muet)", "リポジトリを30分スヌーズ（ミュート）", "저장소 30분 스누즈(음소거)", "仓库稍后提醒 30 分钟（静音）",
  ],
  inboxSnoozedToast: [
    "Repository snoozed for 30 minutes", "Repository für 30 Minuten schlummert", "Repositorio pospuesto 30 minutos",
    "Dépôt reporté de 30 minutes", "リポジトリを30分スヌーズしました", "저장소를 30분 스누즈했습니다", "仓库已静音 30 分钟",
  ],
  inboxActionUnack: [
    "Clear Acknowledgement", "Bestätigung löschen", "Borrar reconocimiento",
    "Effuser l'accusé", "確認を解除", "확인 해제", "清除确认",
  ],
  switcherSearchPlaceholder: [
    "Search workspaces by repo, branch or agent task", "Workspaces nach Repo, Branch oder Agent-Aufgabe durchsuchen", "Busca workspaces por repositorio, rama o tarea del agente",
    "Rechercher des workspaces par dépôt, branche ou tâche d'agent", "リポジトリ・ブランチ・エージェントのタスクでワークスペースを検索", "저장소, 브랜치 또는 에이전트 작업으로 워크스페이스 검색", "按仓库、分支或智能体任务搜索工作区",
  ],
  switcherNoMatch: [
    "No matching workspace", "Kein passender Workspace", "Ningún workspace coincidente",
    "Aucun workspace correspondant", "一致するワークスペースがありません", "일치하는 워크스페이스가 없습니다", "没有匹配的工作区",
  ],
  switcherNoMatchHint: [
    "The cockpit shows every braided repo and its agent tabs", "Das Cockpit zeigt jedes verbundene Repo mit seinen Agent-Tabs", "El cockpit muestra cada repo conectado y sus pestañas de agente",
    "Le cockpit affiche chaque dépôt associé et ses onglets d'agent", "コックピットは接続中のリポジトリとそのエージェントタブを表示します", "콕핏은 연결된 각 저장소와 에이전트 탭을 표시합니다", "驾驶舱会显示每个已关联仓库及其智能体标签页",
  ],
  switcherFocusAgent: [
    "Focus Agent Tab", "Agent-Tab fokussieren", "Enfocar pestaña del agente",
    "Focusser l'onglet de l'agent", "エージェントタブをフォーカス", "에이전트 탭 포커스", "聚焦智能体标签页",
  ],
  switcherOpenEditor: [
    "Open in Editor", "Im Editor öffnen", "Abrir en el editor", "Ouvrir dans l'éditeur", "エディタで開く", "에디터에서 열기", "在编辑器中打开",
  ],
  switcherOpenTerminal: [
    "Open in Terminal", "Im Terminal öffnen", "Abrir en la terminal", "Ouvrir dans le terminal", "ターミナルで開く", "터미널에서 열기", "在终端中打开",
  ],
  pinTabPinnedToast: [
    "Pinned — the matcher learns (M70)", "Gepinnt — der Matcher lernt (M70)", "Fijado — el emparejador aprende (M70)",
    "Épinglé — le correspondant apprend (M70)", "ピン留めしました — マッチャーが学習します (M70)", "고정됨 — 매처가 학습합니다 (M70)", "已固定 — 匹配器会学习（M70）",
  ],
  pinTabSearchPlaceholder: [
    "Filter agent tabs", "Agent-Tabs filtern", "Filtrar pestañas de agente",
    "Filtrer les onglets d'agent", "エージェントタブを絞り込み", "에이전트 탭 필터링", "筛选智能体标签页",
  ],
  pinTabCandidatesPlaceholder: [
    "Filter candidate repos", "Kandidaten-Repos filtern", "Filtrar repositorios candidatos",
    "Filtrer les dépôts candidats", "候補リポジトリを絞り込み", "후보 저장소 필터링", "筛选候选仓库",
  ],
  pinTabCandidatesTitle: [
    "Pin to repository", "An Repository pinnen", "Fijar al repositorio",
    "Épingler au dépôt", "リポジトリにピン留め", "저장소에 고정", "固定到仓库",
  ],
  pinTabPinTo: [
    "Pin To Repo…", "An Repo pinnen…", "Fijar al repositorio…", "Épingler au dépôt…", "リポジトリにピン留め…", "저장소에 고정…", "固定到仓库…",
  ],
  pinTabPinAction: [
    "Pin To This Repo", "An dieses Repo pinnen", "Fijar a este repositorio",
    "Épingler à ce dépôt", "このリポジトリにピン留め", "이 저장소에 고정", "固定到此仓库",
  ],
  pinTabCopyLink: [
    "Copy Conversation Link", "Konversationslink kopieren", "Copiar enlace de conversación",
    "Copier le lien de la conversation", "会話リンクをコピー", "대화 링크 복사", "复制会话链接",
  ],
  sessionsSearchPlaceholder: [
    "Search sessions by title, agent or repo", "Sitzungen nach Titel, Agent oder Repo durchsuchen", "Busca sesiones por título, agente o repositorio",
    "Rechercher des sessions par titre, agent ou dépôt", "タイトル・エージェント・リポジトリでセッションを検索", "제목, 에이전트 또는 저장소로 세션 검색", "按标题、智能体或仓库搜索会话",
  ],
  sessionsNoMatch: [
    "No matching sessions", "Keine passenden Sitzungen", "Ningunas sesiones coincidentes",
    "Aucune session correspondante", "一致するセッションがありません", "일치하는 세션이 없습니다", "没有匹配的会话",
  ],
  sessionsNoMatchHint: [
    "Sessions appear once agents report through the daemon", "Sitzungen erscheinen, sobald Agents über den Daemon melden", "Las sesiones aparecen cuando los agentes informan al daemon",
    "Les sessions apparaissent quand les agents rapportent via le daemon", "エージェントがデーモン経由で報告するとセッションが表示されます", "에이전트가 데몬을 통해 보고하면 세션이 표시됩니다", "智能体通过守护进程上报后会话即会显示",
  ],
  sessionsOpenRepo: [
    "Open Bound Repo in Editor", "Zugeordnetes Repo im Editor öffnen", "Abrir el repositorio asignado en el editor",
    "Ouvrir le dépôt associé dans l'éditeur", "割り当てられたリポジトリをエディタで開く", "바인딩된 저장소를 에디터에서 열기", "在编辑器中打开绑定的仓库",
  ],
  sessionsCopyId: [
    "Copy Session Id", "Sitzungs-ID kopieren", "Copiar id de sesión",
    "Copier l'identifiant de session", "セッション ID をコピー", "세션 ID 복사", "复制会话 ID",
  ],
};

function poEntry(id, text, locale) {
  const escaped = text.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
  return [
    "#. js-lingui-explicit-id",
    `#: src/lib+src/view-model (M103/M105 milestone strings)`,
    `msgid "${id}"`,
    `msgstr "${escaped}"`,
    "",
  ].join("\n");
}

let added = 0;
for (const [index, locale] of LOCALES.entries()) {
  const file = path.join(RAYCAST, locale, "messages.po");
  const existing = fs.readFileSync(file, "utf8");
  const have = new Set([...existing.matchAll(/^msgid "((?:[^"\\]|\\.)*)"$/gm)].map((m) => m[1]));
  const additions = [];
  for (const [id, translations] of Object.entries(STRINGS)) {
    if (have.has(id)) continue;
    additions.push(poEntry(id, translations[index], locale));
  }
  if (additions.length === 0) {
    console.log(`${locale}: up to date`);
    continue;
  }
  fs.writeFileSync(file, existing.replace(/\n*$/, "\n") + additions.join("\n"));
  added += additions.length;
  console.log(`${locale}: +${additions.length} entries`);
}
console.log(`done — ${added} entries added`);
