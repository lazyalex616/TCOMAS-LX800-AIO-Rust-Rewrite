import { readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { createPublicKey, verify, createHash } from "node:crypto";
const { version, plugins } = JSON.parse(
  readFileSync(new URL("./src-tauri/tauri.conf.json", import.meta.url)),
);
const pub = Buffer.from(
  Buffer.from(plugins.updater.pubkey, "base64").toString().split("\n")[1],
  "base64",
);
const key = createPublicKey({
  format: "der",
  type: "spki",
  key: Buffer.concat([
    Buffer.from("302a300506032b6570032100", "hex"),
    pub.subarray(10),
  ]),
});
const [notes, ...entries] = process.argv.slice(2);
if (!notes || !entries.length)
  throw Error(
    'Usage: node release.mjs "release notes" windows-x86_64=installer.exe [...]',
  );
const platforms = {};
for (const entry of entries) {
  const sep = entry.indexOf("=");
  const target = entry.slice(0, sep),
    file = entry.slice(sep + 1);
  const signature = readFileSync(file + ".sig", "utf8").trim();
  const [, packet, trusted, globalSig] = Buffer.from(signature, "base64")
    .toString()
    .split(/\r?\n/);
  const sig = Buffer.from(packet, "base64");
  const bytes = readFileSync(file);
  const digest =
    sig.toString("ascii", 0, 2) === "ED"
      ? createHash("blake2b512").update(bytes).digest()
      : bytes;
  if (
    !sig.subarray(2, 10).equals(pub.subarray(2, 10)) ||
    !verify(null, digest, key, sig.subarray(10)) ||
    !verify(
      null,
      Buffer.concat([
        sig.subarray(10),
        Buffer.from(trusted.slice("trusted comment: ".length)),
      ]),
      key,
      Buffer.from(globalSig, "base64"),
    )
  )
    throw Error("Invalid update signature for " + target);
  platforms[target] = {
    signature,
    url:
      "https://github.com/lazyalex616/TCOMAS-LX800-AIO-Rust-Rewrite/releases/download/v" +
      version +
      "/" +
      encodeURIComponent(basename(file).replaceAll(" ", ".")),
  };
}
writeFileSync(
  join("dist", "latest.json"),
  JSON.stringify(
    { version, notes, pub_date: new Date().toISOString(), platforms },
    null,
    2,
  ) + "\n",
);
