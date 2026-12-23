import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";
import { createDaemonGateway } from "./setupGateway";

/**
 * The wizard's daemon gateway (M103 T1) against the M24 fake daemon over a
 * real UDS socket — the same surfaces the wizard command calls at runtime,
 * no macOS required. Also the drift check for the M103/M105 fake-daemon
 * catalogue additions (`repo.list`, `config.get`, `session.list`,
 * `learning.*`).
 */
describe("lib/setupGateway", () => {
  let daemon: FakeBraidDaemon;
  let socketPath: string;

  beforeEach(async () => {
    daemon = new FakeBraidDaemon();
    socketPath = await daemon.start();
    daemon.setRepos([{ name: "braid", path: "/dev/braid", pinned: true }]);
    daemon.setConfig({ favorite_editor: "cursor" });
  });

  afterEach(async () => {
    await daemon.stop();
  });

  it("reads the repository catalogue and the config", async () => {
    const gateway = createDaemonGateway({ socketPath });
    const repos = await gateway.listRepos();
    expect(repos).toEqual([
      { name: "braid", path: "/dev/braid", pinned: true },
    ]);
    const config = await gateway.getConfig();
    expect(config.favorite_editor).toBe("cursor");
    expect(config.auto_download_zip).toBe(false);
  });

  it("derives the browsers seen on the dashboard", async () => {
    daemon.setSnapshot([
      {
        repo_name: "braid",
        tabs: [
          { browser: "firefox" },
          { browser: "chrome" },
          { browser: "firefox" },
        ],
      },
    ]);
    const { browsers } = await createDaemonGateway({
      socketPath,
    }).getDashboard();
    expect(browsers).toEqual(["chrome", "firefox"]);
  });

  it("writes config patches and pins a repository via the Act verbs", async () => {
    const gateway = createDaemonGateway({ socketPath });
    const changed = await gateway.setConfig({ notify_when_focused: true });
    expect(changed).toEqual(["notify_when_focused"]);
    expect((await gateway.getConfig()).notify_when_focused).toBe(true);

    const added = await gateway.addRepo("/dev/guiwright");
    expect(added).toEqual({
      name: "guiwright",
      path: "/dev/guiwright",
      pinned: true,
    });
    expect(await gateway.listRepos()).toHaveLength(2);

    await gateway.setRepoRoot("/dev");
    expect(daemon.getRootDir()).toBe("/dev");
  });
});
