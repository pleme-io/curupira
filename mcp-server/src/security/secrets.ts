import { execFile } from 'node:child_process';
import { promisify } from 'node:util';

const run = promisify(execFile);

export const SECRET_REF_PREFIX = 'op://';

const SECRET_REF_SHAPE = /^op:\/\/[^/]+\/[^/]+\/[^/]+(\/[^/]+)?$/;

export type SecretReader = (ref: string) => Promise<string>;

export function isSecretRef(value: string): boolean {
  return value.startsWith(SECRET_REF_PREFIX);
}

export const opRead: SecretReader = async (ref) => {
  const { stdout } = await run(process.env.CURUPIRA_OP_BIN ?? 'op', ['read', '--no-newline', ref], {
    timeout: 30_000,
    maxBuffer: 1 << 20,
  });
  return stdout;
};

const live = new Set<string>();

export interface Resolved {
  value: string;
  secret: boolean;
  release: () => void;
}

export async function resolveValue(value: string, read: SecretReader = opRead): Promise<Resolved> {
  if (!isSecretRef(value)) {
    return { value, secret: false, release: () => {} };
  }
  if (!SECRET_REF_SHAPE.test(value)) {
    throw new Error(`a secret reference is op://vault/item/field[/subfield]; got one with ${value.split('/').length - 2} path part(s)`);
  }
  let secret: string;
  try {
    secret = await read(value);
  } catch (error) {
    const why = error instanceof Error ? error.message.split('\n')[0] : 'unknown';
    throw new Error(`1Password could not resolve ${value}: ${why}`);
  }
  if (secret.length === 0) {
    throw new Error(`1Password resolved ${value} to an empty value`);
  }
  live.add(secret);
  return { value: secret, secret: true, release: () => live.delete(secret) };
}

export const REDACTED = '[secret]';

export function scrub<T>(input: T): T {
  if (live.size === 0) {
    return input;
  }
  if (typeof input === 'string') {
    let out: string = input;
    for (const s of live) {
      out = out.split(s).join(REDACTED);
    }
    return out as unknown as T;
  }
  if (Array.isArray(input)) {
    return input.map((v) => scrub(v)) as unknown as T;
  }
  if (input !== null && typeof input === 'object') {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(input as Record<string, unknown>)) {
      out[k] = scrub(v);
    }
    return out as T;
  }
  return input;
}

export function liveSecretCount(): number {
  return live.size;
}
