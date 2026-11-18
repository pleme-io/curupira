import { describe, expect, it } from 'vitest';
import { isSecretRef, liveSecretCount, REDACTED, resolveValue, scrub } from '../../security/secrets.js';

const reader = (table: Record<string, string>) => async (ref: string) => {
  if (!(ref in table)) {
    throw new Error(`[ERROR] "${ref}" isn't an item`);
  }
  return table[ref];
};

describe('secret references', () => {
  it('a plain value passes through untouched and is not a secret', async () => {
    const r = await resolveValue('admin', reader({}));
    expect(r).toMatchObject({ value: 'admin', secret: false });
    expect(isSecretRef('admin')).toBe(false);
  });

  it('an op:// reference resolves through the reader and is held as a live secret until released', async () => {
    const before = liveSecretCount();
    const r = await resolveValue('op://Private/router/password', reader({ 'op://Private/router/password': 's3cr3t-value' }));
    expect(r).toMatchObject({ value: 's3cr3t-value', secret: true });
    expect(liveSecretCount()).toBe(before + 1);
    r.release();
    expect(liveSecretCount()).toBe(before);
  });

  it('a malformed reference is refused before the reader runs', async () => {
    let called = false;
    await expect(
      resolveValue('op://Private/router', async () => {
        called = true;
        return 'x';
      })
    ).rejects.toThrow('op://vault/item/field');
    expect(called).toBe(false);
  });

  it('a reader failure names the reference, never a value', async () => {
    await expect(resolveValue('op://Private/missing/password', reader({}))).rejects.toThrow(
      /1Password could not resolve op:\/\/Private\/missing\/password/
    );
  });

  it('an empty resolved value is refused rather than typed', async () => {
    await expect(resolveValue('op://Private/blank/password', reader({ 'op://Private/blank/password': '' }))).rejects.toThrow(
      'empty value'
    );
  });

  it('scrub replaces a live secret anywhere in a log payload, and nothing once it is released', async () => {
    const r = await resolveValue('op://Private/router/password', reader({ 'op://Private/router/password': 'hunter2-long' }));
    const payload = { method: 'Runtime.evaluate', params: { expression: `el.value = "hunter2-long";`, list: ['hunter2-long'] } };
    expect(JSON.stringify(scrub(payload))).not.toContain('hunter2-long');
    expect(scrub(payload).params.expression).toContain(REDACTED);
    r.release();
    expect(scrub(payload)).toBe(payload);
  });
});
