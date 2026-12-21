import path from 'node:path';
import { fileURLToPath } from 'node:url';

/**
 * Directory of the current module, in both plain ESM execution and the
 * single-file CJS bundle esbuild produces for the desktop shell. In the
 * bundle `import.meta.url` is empty, so we fall back to the CJS `__dirname`
 * that Node injects, and finally to the working directory.
 */
export function moduleDir(metaUrl: string): string {
  try {
    return path.dirname(fileURLToPath(metaUrl));
  } catch {
    const globalDir = (globalThis as { __dirname?: unknown }).__dirname;
    if (typeof globalDir === 'string' && globalDir.length > 0) return globalDir;
    return process.cwd();
  }
}
