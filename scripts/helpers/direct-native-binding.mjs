import { createRequire } from 'node:module';
import path from 'node:path';

export function createDirectNativeBinding(relativeCandidates, options = {}) {
  const nodeRequire = createRequire(import.meta.url);
  const unwrapError = options.unwrapError === true;
  let nativeBinding = null;

  function candidateNativePaths() {
    return relativeCandidates.map((candidate) => path.resolve(process.cwd(), candidate));
  }

  function getNativeBinding() {
    if (nativeBinding) return nativeBinding;
    const failures = [];
    for (const candidate of candidateNativePaths()) {
      try {
        nativeBinding = nodeRequire(candidate);
        if (nativeBinding && typeof nativeBinding === 'object') {
          return nativeBinding;
        }
      } catch (error) {
        failures.push(`${candidate}: ${error instanceof Error ? error.message : String(error)}`);
      }
    }
    throw new Error(`router_hotpath_napi native binding not found:\n${failures.join('\n')}`);
  }

  function nativeFn(name) {
    const fn = getNativeBinding()[name];
    if (typeof fn !== 'function') {
      throw new Error(`${name} native export is required`);
    }
    return fn;
  }

  function parseNativeRecord(raw, capability) {
    if (unwrapError) {
      if (raw instanceof Error) {
        throw raw;
      }
      if (raw && typeof raw === 'object' && typeof raw.message === 'string') {
        throw new Error(raw.message);
      }
    }
    if (typeof raw !== 'string' || raw.length === 0) {
      throw new Error(`${capability} returned invalid payload`);
    }
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      throw new Error(`${capability} returned non-object payload`);
    }
    return parsed;
  }

  return { nativeFn, parseNativeRecord };
}