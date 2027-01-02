import { spawnSync } from 'node:child_process';

export function isPidAlive(pid) {
  if (!Number.isFinite(pid) || pid <= 0) {
    return false;
  }
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

export function readProcessCommand(pid) {
  if (process.platform === 'win32') {
    return '';
  }
  try {
    const result = spawnSync('ps', ['-p', String(pid), '-o', 'command='], { encoding: 'utf8' });
    if (result.error || Number(result.status ?? 0) !== 0) {
      return '';
    }
    return String(result.stdout || '').trim();
  } catch {
    return '';
  }
}
