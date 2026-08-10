import { build } from 'esbuild';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const outfile = resolve(root, 'src-tauri/resources/mcp-server.bundle.js');

const result = await build({
  entryPoints: [resolve(root, 'src-tauri/resources/mcp-server.js')],
  outfile,
  bundle: true,
  platform: 'node',
  format: 'esm',
  target: 'node18',
  legalComments: 'none',
  write: false,
});

const bundled = Buffer.from(result.outputFiles[0].contents);
let existing = null;
try {
  existing = await readFile(outfile);
} catch (error) {
  if (error.code !== 'ENOENT') throw error;
}

if (!existing?.equals(bundled)) {
  await mkdir(dirname(outfile), { recursive: true });
  await writeFile(outfile, bundled);
  console.log('Updated MCP server bundle.');
} else {
  console.log('MCP server bundle is already current.');
}
