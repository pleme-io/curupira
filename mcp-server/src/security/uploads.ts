import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

export const UPLOAD_ROOT_ENV = 'CURUPIRA_UPLOAD_ROOT';

export function uploadRoot(env: NodeJS.ProcessEnv = process.env): string {
  const set = env[UPLOAD_ROOT_ENV]?.trim();
  return set ? set : path.join(os.homedir(), '.local', 'share', 'curupira', 'uploads');
}

export type UploadVerdict = { ok: true; files: string[]; names: string[] } | { ok: false; error: string };

export function resolveUploads(value: unknown, root: string = uploadRoot()): UploadVerdict {
  const raw = typeof value === 'string' ? value : '';
  const asked = raw.split(/\r?\n/).map((p) => p.trim()).filter((p) => p.length > 0);
  if (asked.length === 0) {
    return { ok: false, error: "pass 'value': one absolute file path, or several separated by newlines" };
  }
  let realRoot: string;
  try {
    realRoot = fs.realpathSync(root);
    if (!fs.statSync(realRoot).isDirectory()) return { ok: false, error: `upload root ${root} is not a directory` };
  } catch {
    return { ok: false, error: `upload root ${root} does not exist; create it or set ${UPLOAD_ROOT_ENV}` };
  }
  const files: string[] = [];
  for (const p of asked) {
    if (!path.isAbsolute(p)) return { ok: false, error: `refused: ${p} is not an absolute path` };
    let real: string;
    try {
      real = fs.realpathSync(p);
    } catch {
      return { ok: false, error: `refused: ${p} does not exist` };
    }
    const rel = path.relative(realRoot, real);
    if (!rel || rel === '..' || rel.startsWith('..' + path.sep) || path.isAbsolute(rel)) {
      return { ok: false, error: `refused: ${p} resolves to ${real}, outside the upload root ${realRoot}` };
    }
    if (!fs.statSync(real).isFile()) return { ok: false, error: `refused: ${p} is not a regular file` };
    files.push(real);
  }
  return { ok: true, files, names: files.map((f) => path.basename(f)) };
}
