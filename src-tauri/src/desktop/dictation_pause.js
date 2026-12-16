// macOS JavaScript for Automation。只访问已经启动的播放器，不发送播放/暂停切换键。
ObjC.import("AppKit");
const pauseActions = [];
const resumeActions = [];
function attempt(action) {
  try { action(); } catch (error) {
    console.log("[dictation-media] 播放器控制失败 " + error.errorNumber);
  }
}
for (const id of ["com.apple.Music", "com.spotify.client", "com.apple.QuickTimePlayerX"]) {
  attempt(() => {
    const apps = $.NSRunningApplication.runningApplicationsWithBundleIdentifier(id);
    if (!apps.count) return;
    const process = apps.firstObject;
    const player = Application(id);
    const alive = () => !process.isTerminated;
    if (id === "com.apple.QuickTimePlayerX") {
      for (const win of player.windows()) {
        const window = player.windows.byId(win.id());
        const movie = window.document();
        if (!movie || !movie.exists() || !movie.playing()) continue;
        pauseActions.push(() => {
          if (!alive() || !window.exists() || !movie.playing()) return;
          movie.pause();
          resumeActions.push(() => {
            if (alive() && window.exists() && !movie.playing()) movie.play();
          });
        });
      }
    } else if (player.playerState() === "playing") {
      const track = () => id === "com.apple.Music" ? player.currentTrack.persistentID() : player.currentTrack.id();
      pauseActions.push(() => {
        if (!alive() || player.playerState() !== "playing") return;
        const original = track();
        player.pause();
        resumeActions.push(() => {
          if (alive() && player.playerState() === "paused" && track() === original) player.play();
        });
      });
    }
  });
}
if (pauseActions.length) {
  const input = $.NSFileHandle.fileHandleWithStandardInput;
  $.NSFileHandle.fileHandleWithStandardOutput.writeData($("?").dataUsingEncoding($.NSUTF8StringEncoding));
  if (input.readDataOfLength(1).length) {
    try {
      pauseActions.forEach(attempt);
      input.readDataToEndOfFile;
    } finally {
      resumeActions.forEach(attempt);
    }
  }
}
