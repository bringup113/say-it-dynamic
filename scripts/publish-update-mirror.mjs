import crypto from "node:crypto";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

import { extractReleaseNotesBody } from "./release-notes.mjs";
import {
  GITHUB_REPO,
  MANIFEST_FILENAME,
  MANIFEST_TAG,
  buildAssetUrls,
  isPrerelease,
  mergeReleaseIntoManifest,
  signManifestPayload,
  verifySignedManifest,
} from "./updater-manifest.mjs";

function sha256File(filePath) {
  const hash = crypto.createHash("sha256");
  const fd = fs.openSync(filePath, "r");
  try {
    const buffer = Buffer.allocUnsafe(1024 * 1024);
    while (true) {
      const read = fs.readSync(fd, buffer, 0, buffer.length, null);
      if (read === 0) break;
      hash.update(buffer.subarray(0, read));
    }
  } finally {
    fs.closeSync(fd);
  }
  return hash.digest("hex");
}

function resolvePlatformKey(filename, version) {
  const prefix = `SayIt_${version}_`;
  if (!filename.startsWith(prefix)) return null;
  const suffix = filename.slice(prefix.length).toLowerCase();
  if (suffix === "x64-setup.exe") return "windows-x86_64";
  if (suffix === "arm64.dmg") return "macos-aarch64";
  return null;
}

async function loadExistingManifestPayload() {
  const url = `https://github.com/${GITHUB_REPO}/releases/download/${MANIFEST_TAG}/${MANIFEST_FILENAME}`;
  const response = await fetch(url, { signal: AbortSignal.timeout(30_000) });
  if (response.status === 404) return null;
  if (!response.ok) throw new Error(`读取动态版更新清单失败：HTTP ${response.status}`);
  return verifySignedManifest(await response.json());
}

function uploadManifestToGithub(manifestFile) {
  process.env.GH_REPO = GITHUB_REPO;
  let exists = false;
  try {
    execFileSync("gh", ["release", "view", MANIFEST_TAG], { stdio: "ignore" });
    exists = true;
  } catch {
    exists = false;
  }
  if (!exists) {
    execFileSync(
      "gh",
      [
        "release",
        "create",
        MANIFEST_TAG,
        manifestFile,
        "--title",
        "自动更新清单",
        "--notes",
        "供「说吧!」客户端检查更新使用的签名清单，非软件发行版。",
        "--prerelease",
        "--latest=false",
      ],
      { stdio: "inherit" },
    );
  } else {
    execFileSync("gh", ["release", "upload", MANIFEST_TAG, manifestFile, "--clobber"], {
      stdio: "inherit",
    });
  }
}

async function main() {
  const root = process.cwd();
  const assetsDir = process.argv[2] || path.join(root, "release-assets");
  const signingKey = process.env.UPDATER_SIGNING_PRIVATE_KEY?.trim();

  if (!signingKey) {
    throw new Error("缺少环境变量 UPDATER_SIGNING_PRIVATE_KEY，无法签署更新清单。");
  }

  const pkg = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
  const version = pkg.version;
  const tag = `v${version}`;
  const prerelease = isPrerelease(version);
  const changelog = fs.readFileSync(path.join(root, "CHANGELOG.md"), "utf8");
  const notesBody = extractReleaseNotesBody(changelog, version);
  const entries = fs.readdirSync(assetsDir);
  const manifestAssets = {};
  for (const filename of entries) {
    const platform = resolvePlatformKey(filename, version);
    if (!platform) continue;
    if (manifestAssets[platform]) {
      throw new Error(`release-assets 存在重复的 ${platform} 安装包：${filename}`);
    }
    const filePath = path.join(assetsDir, filename);
    const stat = fs.statSync(filePath);
    const sha256 = sha256File(filePath);
    manifestAssets[platform] = {
      filename,
      sizeBytes: stat.size,
      sha256,
      urls: buildAssetUrls({ tag, filename }),
    };
  }

  for (const requiredPlatform of ["windows-x86_64", "macos-aarch64"]) {
    if (!manifestAssets[requiredPlatform]) {
      throw new Error(`release-assets 缺少 ${requiredPlatform} 对应的安装包。`);
    }
  }

  const previousPayload = await loadExistingManifestPayload();
  const releaseEntry = {
    version,
    tag,
    pubDate: new Date().toISOString(),
    prerelease,
    notes: notesBody,
    releaseUrl: `https://github.com/${GITHUB_REPO}/releases/tag/${encodeURIComponent(tag)}`,
    assets: manifestAssets,
  };
  const nextPayload = mergeReleaseIntoManifest(previousPayload, releaseEntry);
  const signedEnvelope = signManifestPayload(nextPayload, signingKey);
  verifySignedManifest(signedEnvelope);

  const manifestFile = path.join(assetsDir, MANIFEST_FILENAME);
  fs.writeFileSync(manifestFile, `${JSON.stringify(signedEnvelope, null, 2)}\n`, "utf8");

  console.log(`[GitHub] 更新签名清单：${MANIFEST_TAG}/${MANIFEST_FILENAME}`);
  uploadManifestToGithub(manifestFile);
  console.log(`动态版更新清单发布完成：${tag}（${prerelease ? "beta" : "stable"}）`);
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
