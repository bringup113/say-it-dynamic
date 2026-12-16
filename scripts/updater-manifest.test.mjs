import assert from "node:assert/strict";
import crypto from "node:crypto";
import test from "node:test";

import {
  buildAssetUrls,
  compareSemver,
  isPrerelease,
  mergeReleaseIntoManifest,
  shouldAdvanceStableLatest,
  signManifestPayload,
  verifySignedManifest,
} from "./updater-manifest.mjs";

function makeRelease(version) {
  return {
    version,
    tag: `v${version}`,
    pubDate: "2026-12-06T00:00:00.000Z",
    prerelease: isPrerelease(version),
    notes: `- 版本 ${version}`,
    releaseUrl: `https://github.com/bringup113/say-it-dynamic/releases/tag/v${version}`,
    assets: {},
  };
}

test("语义化版本比较正确处理正式版、测试版与多位数序号", () => {
  assert.equal(compareSemver("2.0.0", "2.0.0-beta.1"), 1);
  assert.equal(compareSemver("2.0.0-beta.2", "2.0.0-beta.1"), 1);
  assert.equal(compareSemver("2.1.0-dynamic.10", "2.1.0-dynamic.2"), 1);
  assert.equal(compareSemver("2.0.1-beta.1", "2.0.0"), 1);
  assert.equal(compareSemver("2.0.0", "2.0.0"), 0);
});

test("发布 beta 不覆盖已有正式版；发布更高正式版同时推进 beta 通道", () => {
  const step1 = mergeReleaseIntoManifest(null, makeRelease("2.0.0"));
  assert.equal(step1.channels.stable.version, "2.0.0");
  assert.equal(step1.channels.beta.version, "2.0.0");

  const step2 = mergeReleaseIntoManifest(step1, makeRelease("2.0.1-beta.1"));
  assert.equal(step2.channels.stable.version, "2.0.0");
  assert.equal(step2.channels.beta.version, "2.0.1-beta.1");

  const step3 = mergeReleaseIntoManifest(step2, makeRelease("2.0.1"));
  assert.equal(step3.channels.stable.version, "2.0.1");
  assert.equal(step3.channels.beta.version, "2.0.1");

  const step4 = mergeReleaseIntoManifest(step2, makeRelease("2.0.0"));
  assert.equal(step4.channels.stable.version, "2.0.0");
  assert.equal(step4.channels.beta.version, "2.0.1-beta.1");

  const step5 = mergeReleaseIntoManifest(step3, makeRelease("2.0.0"));
  assert.equal(step5.channels.stable.version, "2.0.1");
  assert.equal(step5.channels.beta.version, "2.0.1");
});

test("只有不低于当前稳定版的正式版才推进 latest 固定直链通道", () => {
  assert.equal(shouldAdvanceStableLatest("2.0.0", null), true);
  assert.equal(shouldAdvanceStableLatest("2.0.0", "2.0.0"), true);
  assert.equal(shouldAdvanceStableLatest("2.1.0", "2.0.0"), true);
  assert.equal(shouldAdvanceStableLatest("2.0.1", "2.1.0"), false);
  assert.equal(shouldAdvanceStableLatest("2.2.0-beta.1", "2.1.0"), false);
});

test("安装包只从动态版仓库下载", () => {
  const urls = buildAssetUrls({ tag: "v2.0.0", filename: "SayIt_2.0.0_x64-setup.exe" });
  assert.deepEqual(urls, [
    "https://github.com/bringup113/say-it-dynamic/releases/download/v2.0.0/SayIt_2.0.0_x64-setup.exe",
  ]);
});

test("更新清单 Ed25519 签名可被公钥验过，篡改正文即失败", () => {
  const { publicKey, privateKey } = crypto.generateKeyPairSync("ed25519");
  const pem = privateKey.export({ type: "pkcs8", format: "pem" });
  const spki = publicKey.export({ type: "spki", format: "der" });
  const pubBase64 = spki.subarray(spki.length - 32).toString("base64");

  const payload = mergeReleaseIntoManifest(null, makeRelease("2.0.0"), "2026-12-06T00:00:00.000Z");
  const signed = signManifestPayload(payload, pem);
  const verified = verifySignedManifest(signed, pubBase64);
  assert.deepEqual(verified, payload);

  const tampered = { ...signed, payload: signed.payload.replace("2.0.0", "2.0.9") };
  assert.throws(() => verifySignedManifest(tampered, pubBase64), /签名验证失败/);
});
