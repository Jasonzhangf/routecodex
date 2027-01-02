import fs from 'node:fs/promises';
import path from 'node:path';

export async function* walkJsonFiles(root) {
  const stack = [root];
  while (stack.length) {
    const current = stack.pop();
    let entries;
    try {
      entries = await fs.readdir(current, { withFileTypes: true });
    } catch {
      continue;
    }
    for (const entry of entries) {
      const full = path.join(current, entry.name);
      if (entry.isDirectory()) {
        stack.push(full);
      } else if (entry.isFile() && entry.name.toLowerCase().endsWith('.json')) {
        yield full;
      }
    }
  }
}

export function extractSampleRequestId(filePath) {
  const base = path.basename(filePath);
  const match = base.match(/^(req_\d+_[^_]+)/);
  return match ? match[1] : base;
}