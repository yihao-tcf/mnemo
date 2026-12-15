// 发布前只把可编辑的本地原件嵌入既有安全壳，不改页面代码或交互。
import { readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { createHash } from 'node:crypto';

// 原型是单文件 HTML；限制输入大小，防止误把归档或其他大文件作为发布入口。
const maximumSourceBytes = 20 * 1024 * 1024;
const projectRoot = fileURLToPath(new URL('../', import.meta.url));
const source = readFileSync(new URL('../prototype.html', import.meta.url));
const document = source.toString('utf8');
const template = readFileSync(new URL('./sandbox-shell.html', import.meta.url), 'utf8');
if (source.length > maximumSourceBytes || !/^<!doctype html>/i.test(document)) {
  throw new Error('原型必须是大小不超过 20 MiB 的完整 HTML / Expected an HTML document up to 20 MiB.');
}
if (!template.includes('sandbox="allow-scripts"') || template.split('__LOCAL_DOCUMENT__').length !== 2) {
  throw new Error('安全壳或原型占位符不匹配 / Invalid sandbox shell or document placeholder.');
}
// 对 HTML 属性中的原件进行转义，保证引号和标签不能穿出 iframe 属性边界。
const escapes = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#x27;' };
const escapedDocument = document.replace(/[&<>"']/g, character => escapes[character]);
const output = template.replace('__LOCAL_DOCUMENT__', escapedDocument);
mkdirSync(`${projectRoot}/dist`, { recursive: true });
writeFileSync(`${projectRoot}/dist/index.html`, output);
console.log(JSON.stringify({ source_sha256: createHash('sha256').update(source).digest('hex'), sandbox: 'allow-scripts', entrypoint: 'dist/index.html' }));
