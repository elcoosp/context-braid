/** @type {import('@lingui/conf').LinguiConfig} */
export default {
  locales: ['en', 'fr', 'zh-CN', 'zh-TW', 'pt-BR', 'ja', 'de', 'es', 'it', 'nl', 'pl', 'ru', 'tr', 'ko'],
  sourceLocale: 'en',
  compileNamespace: 'ts',
  catalogs: [
    {
      path: '<rootDir>/src/locales/{locale}/messages',
      include: ['src'],
      exclude: ['src/locales/**'],
    },
  ],
};
