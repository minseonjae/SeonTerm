#!/usr/bin/env node
/**
 * 오픈소스 라이선스 고지 파일(THIRD_PARTY_NOTICES.txt) 생성기
 *
 *   npm run notices
 *
 * - Rust: `cargo metadata`로 Cargo.lock의 모든 라이브러리(Windows·macOS·Linux 전부)를 모은다
 * - 화면: package.json dependencies(+ 번들에 포함되는 svelte 런타임)를 node_modules에서 따라간다
 * - 각 패키지에 들어 있는 LICENSE/NOTICE/COPYING 원문을 그대로 싣고, 같은 원문은 한 번만 싣는다
 * - 라이선스 파일이 없는 패키지는 메타데이터의 저자 + 표준 라이선스 원문으로 대신한다
 *
 * 라이브러리를 추가·업데이트하면 다시 실행할 것.
 */
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

const ROOT = path.resolve(__dirname, '..');
const OUT = path.join(ROOT, 'THIRD_PARTY_NOTICES.txt');
const LICENSE_FILE = /^(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT|UNLICENSE)/i;

// ── 표준 라이선스 원문 (패키지에 파일이 없을 때 사용) ──────────────
const MIT_TEXT = `Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.`;

const BSD3_TEXT = `Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.
2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.
3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.`;

// ── 유틸 ──────────────────────────────────────────────────────
const read = (f) => fs.readFileSync(f, 'utf8').replace(/^﻿/, '').replace(/\r\n/g, '\n').trimEnd();
const norm = (s) => s.replace(/\s+/g, ' ').trim();

function licenseFiles(dir) {
  if (!fs.existsSync(dir)) return [];
  return fs
    .readdirSync(dir)
    .filter((f) => LICENSE_FILE.test(f) && fs.statSync(path.join(dir, f)).isFile())
    .sort()
    .map((f) => ({ name: f, text: read(path.join(dir, f)) }));
}

/** "MIT OR Apache-2.0" 같은 선택형이면 고지에 쓸 하나를 고른다 (MIT > Apache-2.0 > BSD) */
function pickStandard(expr) {
  const e = expr || '';
  if (/\bMIT\b/.test(e)) return 'MIT';
  if (/Apache-2\.0/.test(e)) return 'Apache-2.0';
  if (/BSD-3-Clause/.test(e)) return 'BSD-3-Clause';
  return null;
}

// 패키지 목록: { kind, name, version, license, authors, repo, files[] }
const pkgs = [];

// ── Rust ──────────────────────────────────────────────────────
const meta = JSON.parse(
  execFileSync('cargo', ['metadata', '--format-version', '1', '--locked'], {
    cwd: path.join(ROOT, 'src-tauri'),
    maxBuffer: 256 * 1024 * 1024,
    encoding: 'utf8',
  }),
);
let apacheText = null;
for (const p of meta.packages) {
  if (p.source == null) continue; // 우리 앱 자신
  const dir = path.dirname(p.manifest_path);
  const files = licenseFiles(dir);
  const ap = files.find((f) => /APACHE/i.test(f.name) && f.text.length > 9000);
  if (!apacheText && ap) apacheText = ap.text;
  pkgs.push({
    kind: 'Rust crate',
    name: p.name,
    version: p.version,
    license: p.license || (p.license_file ? `see ${p.license_file}` : 'unspecified'),
    authors: (p.authors || []).join(', '),
    repo: p.repository || p.homepage || `https://crates.io/crates/${p.name}`,
    files,
  });
}

// ── npm (실제로 화면 번들에 들어가는 것만) ─────────────────────
const rootPkg = JSON.parse(fs.readFileSync(path.join(ROOT, 'package.json'), 'utf8'));
const seen = new Set();
function walkNpm(name) {
  if (seen.has(name)) return;
  seen.add(name);
  const dir = path.join(ROOT, 'node_modules', name);
  const pj = path.join(dir, 'package.json');
  if (!fs.existsSync(pj)) return;
  const p = JSON.parse(fs.readFileSync(pj, 'utf8'));
  const repo = typeof p.repository === 'string' ? p.repository : p.repository?.url;
  let license = p.license || (Array.isArray(p.licenses) ? p.licenses.map((l) => l.type).join(' OR ') : '');
  const files = licenseFiles(dir);
  if (!license && files.some((f) => /^MIT License/m.test(f.text))) license = 'MIT';
  pkgs.push({
    kind: 'npm package',
    name,
    version: p.version,
    license: license || 'unspecified',
    authors: typeof p.author === 'string' ? p.author : p.author?.name || '',
    repo: (repo || p.homepage || `https://www.npmjs.com/package/${name}`).replace(/^git\+/, ''),
    files,
  });
  for (const d of Object.keys(p.dependencies || {})) walkNpm(d);
}
for (const d of Object.keys(rootPkg.dependencies || {})) walkNpm(d);
walkNpm('svelte'); // devDependency지만 런타임 코드가 번들에 포함됨

// noVNC는 vendor 아래에 다른 라이브러리(pako 등)를 품고 있다
const novncVendor = path.join(ROOT, 'node_modules', '@novnc', 'novnc', 'vendor');
if (!fs.existsSync(novncVendor)) throw new Error('noVNC의 vendor 폴더가 없습니다. 품고 있는 라이브러리의 라이선스가 빠지므로 위치를 확인하세요: ' + novncVendor);
{
  for (const v of fs.readdirSync(novncVendor)) {
    const dir = path.join(novncVendor, v);
    if (!fs.statSync(dir).isDirectory()) continue;
    const files = licenseFiles(dir);
    pkgs.push({
      kind: 'bundled in noVNC',
      name: v,
      version: '',
      license: v === 'pako' ? 'MIT AND Zlib' : 'see noVNC',
      authors: '',
      repo: 'https://github.com/novnc/noVNC/tree/master/vendor',
      files,
    });
  }
}

// ── 같은 라이선스 원문끼리 묶기 ─────────────────────────────────
const groups = new Map(); // key → { texts, pkgs[] }
for (const p of pkgs) {
  let texts = p.files;
  if (!texts.length) {
    const std = pickStandard(p.license);
    const owner = p.authors || `The ${p.name} authors`;
    if (std === 'MIT') texts = [{ name: 'MIT (standard text)', text: `Copyright (c) ${owner}\n\n${MIT_TEXT}` }];
    else if (std === 'BSD-3-Clause') texts = [{ name: 'BSD-3-Clause (standard text)', text: `Copyright (c) ${owner}\n\n${BSD3_TEXT}` }];
    else if (std === 'Apache-2.0' && apacheText) texts = [{ name: 'Apache-2.0 (standard text)', text: apacheText }];
    else texts = [{ name: 'license', text: `Licensed under ${p.license}. See ${p.repo}` }];
  }
  const key = texts.map((t) => norm(t.text)).join('\u0000');
  if (!groups.has(key)) groups.set(key, { texts, pkgs: [] });
  groups.get(key).pkgs.push(p);
}

// ── 출력 ──────────────────────────────────────────────────────
const line = '='.repeat(78);
const out = [];
const today = new Date().toISOString().slice(0, 10);
const count = (k) => pkgs.filter((p) => p.kind === k).length;

out.push(`SeonTerm — Third-party software notices / 오픈소스 라이선스 고지
Generated ${today} by scripts/gen-notices.cjs (npm run notices)

SeonTerm includes the open-source software listed below. Each component is
distributed under its own license; the full license texts follow.
SeonTerm에는 아래 오픈소스 소프트웨어가 포함되어 있으며, 각 구성 요소는 해당 라이선스를 따릅니다.

Components: ${count('Rust crate')} Rust crates, ${count('npm package')} npm packages, ${count('bundled in noVNC')} libraries bundled in noVNC
(The Rust list covers Windows, macOS and Linux builds together.)

${line}
MPL-2.0 SOURCE CODE AVAILABILITY / MPL-2.0 소스 코드 안내
${line}
The following components are licensed under the Mozilla Public License 2.0.
Their source code is available at the locations below:
아래 구성 요소는 MPL-2.0이며, 소스 코드는 다음 위치에서 받을 수 있습니다.
`);
for (const p of pkgs.filter((p) => /MPL/.test(p.license))) out.push(`  - ${p.name} ${p.version}: ${p.repo}`);
out.push(`
All MPL-2.0 components are used unmodified.
MPL-2.0 구성 요소는 모두 수정 없이 사용합니다.
`);

let i = 0;
for (const g of [...groups.values()].sort((a, b) => a.pkgs[0].name.localeCompare(b.pkgs[0].name))) {
  i++;
  out.push(line);
  out.push(`[${i}] ` + g.pkgs.map((p) => `${p.name}${p.version ? ' ' + p.version : ''}`).join(', '));
  const lic = [...new Set(g.pkgs.map((p) => p.license))].join(' | ');
  const repos = [...new Set(g.pkgs.map((p) => p.repo))].slice(0, 3).join(' , ');
  out.push(`License: ${lic}`);
  out.push(`Source: ${repos}`);
  out.push(line);
  for (const t of g.texts) {
    if (g.texts.length > 1) out.push(`--- ${t.name} ---`);
    out.push(t.text, '');
  }
}

fs.writeFileSync(OUT, out.join('\n') + '\n', 'utf8');
const kb = Math.round(fs.statSync(OUT).size / 1024);
console.log(`Wrote ${path.relative(ROOT, OUT)}: ${pkgs.length} components, ${groups.size} license groups, ${kb} KB`);
const unspecified = pkgs.filter((p) => /unspecified|see /.test(p.license));
if (unspecified.length) console.log('Check manually:', unspecified.map((p) => `${p.name} (${p.license})`).join(', '));
