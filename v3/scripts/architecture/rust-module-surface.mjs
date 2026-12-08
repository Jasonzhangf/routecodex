// Architecture gates that concatenate a Rust module must include its split implementation.
// 扫描面 = 母文件 + 该文件的子模块实现（Rust 2021 把 `foo.rs` 的子模块放在同目录 `foo/` 下）。
// 只并入 .rs 文件；母文件不存在对应子模块目录时，行为与改动前完全一致。
import fs from 'node:fs';
import path from 'node:path';

export function isFile(root, file) {
  try {
    return fs.statSync(path.resolve(root, file ?? '')).isFile();
  } catch {
    return false;
  }
}

export function isDirectory(root, directory) {
  try {
    return fs.statSync(path.resolve(root, directory ?? '')).isDirectory();
  } catch {
    return false;
  }
}

// 同目录子模块目录即实现拆分位置；只有母文件中真实声明的 `mod foo;` 才算挂载，
// 未声明的游离 .rs 不属于该模块的编译面。
const MOD_DECLARATION = /^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;/gmu;
export function declaredModules(source) {
  return [...String(source ?? '').matchAll(MOD_DECLARATION)].map((match) => match[1]);
}
export function submoduleFiles(root, file) {
  if (typeof file !== 'string' || !file.endsWith('.rs') || !isFile(root, file)) return [];
  const dir = file.replace(/\.rs$/u, '');
  const source = fs.readFileSync(path.resolve(root, file), 'utf8');
  return declaredModules(source)
    .map((name) => `${dir}/${name}.rs`)
    .filter((candidate) => isFile(root, candidate));
}

// 文档声明的模块归属可以指向子模块定义，但必须落在该模块自己的子模块目录内。
export function rustModuleOwnsFile(root, owner, definition) {
  if (typeof owner !== 'string' || typeof definition !== 'string') return false;
  if (owner === definition) return true;
  return submoduleFiles(root, owner).includes(definition);
}

// 母文件与子模块合并后的完整实现面（供把 M 个文件拼成一整段源码的门禁使用）。
export function mergedModuleSource(root, file, read) {
  return [file, ...submoduleFiles(root, file)].map((part) => read(part)).join('\n');
}
