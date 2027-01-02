export function parseCliFlags(argv, defaults, valueFlags, boolFlags = {}) {
  const out = { ...defaults };
  for (let i = 2; i < argv.length; i += 1) {
    const token = argv[i];
    if (token === '--help' || token === '-h') {
      out.help = true;
    } else if (Object.hasOwn(valueFlags, token) && i + 1 < argv.length) {
      out[valueFlags[token]] = argv[++i];
    } else if (Object.hasOwn(boolFlags, token)) {
      out[boolFlags[token]] = true;
    }
  }
  return out;
}
