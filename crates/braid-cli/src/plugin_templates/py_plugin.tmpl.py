#!/usr/bin/env python3
"""{{PLUGIN_ID}} -- a ContextBraid plugin (the `braid plugin new` Python
scaffold). The SDK ships alongside (`braid_plugin_sdk.py`, copied by the
scaffold); you implement the handler. See README.md.
"""
import braid_plugin_sdk as sdk


class Plugin(sdk.PluginHandler):
    def handle_action(self, action: str, arg):
        if action != "echo":
            # The host gate already refuses undeclared actions (A2);
            # this error reply keeps the protocol honest if one slips in.
            raise ValueError(f"this plugin declares `echo`, got {action!r}")
        return {"echo": arg}


if __name__ == "__main__":
    sdk.serve(Plugin(), sdk.PluginInfo("{{PLUGIN_ID}}", "0.1.0"))
