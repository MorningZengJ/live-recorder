import fs from "node:fs";
import path from "node:path";
import archiver from "archiver";

const root = process.cwd();
const output = path.join(root, "live-recorder-plugin.zip");
const manifestPath = path.join(root, "live-recorder-plugin.json");

if (!fs.existsSync(manifestPath)) {
  console.error("Missing live-recorder-plugin.json");
  process.exit(1);
}
if (!fs.existsSync(path.join(root, "dist/index.js"))) {
  console.error("Missing dist/index.js — run `npm run build` first");
  process.exit(1);
}

const out = fs.createWriteStream(output);
const archive = archiver("zip", { zlib: { level: 9 } });
archive.pipe(out);

archive.file(manifestPath, { name: "live-recorder-plugin.json" });
archive.directory(path.join(root, "dist"), "dist");
for (const optional of ["README.md", "LICENSE", "icon.png", "icon.jpg", "icon.webp"]) {
  const file = path.join(root, optional);
  if (fs.existsSync(file)) archive.file(file, { name: optional });
}

out.on("close", () => {
  console.log(`[pack] ${output} (${archive.pointer()} bytes)`);
});
out.on("error", (error) => {
  console.error(error);
  process.exit(1);
});
await archive.finalize();
