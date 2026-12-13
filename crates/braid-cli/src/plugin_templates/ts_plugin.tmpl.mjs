// {{PLUGIN_ID}} — a ContextBraid plugin (the `braid plugin new`
// TypeScript scaffold). The SDK ships alongside (`braid-plugin-sdk.mjs`,
// copied by the scaffold); you implement the handler. See README.md.
import { PluginHandler, PluginInfo, serve } from './braid-plugin-sdk.mjs';

class Plugin extends PluginHandler {
  async handleAction(action, arg) {
    if (action !== 'echo') {
      // The host gate already refuses undeclared actions (A2); this
      // error reply keeps the protocol honest if one slips in.
      throw new Error(`this plugin declares \`echo\`, got ${action}`);
    }
    return { echo: arg };
  }
}

serve(new Plugin(), new PluginInfo('{{PLUGIN_ID}}', '0.1.0'));
