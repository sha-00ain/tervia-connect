// Copies the viewer into worker/public, so the Worker and the app serve the same page.
import { mkdirSync, readFileSync, writeFileSync, copyFileSync } from 'node:fs';
const root = new URL('..', import.meta.url);
const read = p => readFileSync(new URL(p, root), 'utf8');
const version = read('Cargo.toml').match(/^version = "(.+)"/m)[1];
mkdirSync(new URL('worker/public', root), { recursive: true });
writeFileSync(new URL('worker/public/index.html', root), read('src/viewer.html')
  .replaceAll('{{VERSION}}', version)
  .replaceAll('{{REPO}}', process.env.GITHUB_REPOSITORY || 'YOUR_GITHUB_USERNAME/tervia-connect'));
for (const f of ['links.js', 'logo.png', 'manifest.json']) copyFileSync(new URL('src/' + f, root), new URL('worker/public/' + f, root));
