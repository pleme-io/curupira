import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

import type { Container } from '../../core/di/container.js';
import { createTestContainer, resetTestContainer } from '../test-container.js';
import { SiteToolProviderFactory } from '../../mcp/tools/providers/site-tools.factory.js';
import { LoggerToken, ValidatorToken } from '../../core/di/tokens.js';

const SITE = {
  id: 'desk',
  target: 'browser',
  base_url: 'https://desk.example.invalid',
  match: ['desk.example.invalid'],
  tools: [
    {
      name: 'desk_ticket_act_attach',
      description: 'MUTATES the host: attaches evidence',
      kind: 'act',
      page: 'ticket',
      json_schema: { type: 'object', properties: {}, required: ['authorized_by', 'value'], additionalProperties: false },
      js: 'FILE_TARGET',
      effect: 'mutate',
      describes: 'attaches evidence to the ticket',
      upload: {},
    },
  ],
};

function writeBundle(): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'curupira-up-'));
  const p = path.join(dir, 'sites.bundle.json');
  fs.writeFileSync(p, JSON.stringify({ schema_version: 2, sites: [SITE] }));
  return p;
}

function fakeClient(present: boolean) {
  const sent: Array<{ method: string; params: any }> = [];
  return {
    sent,
    send: async (method: string, params: any) => {
      sent.push({ method, params });
      if (method === 'Runtime.evaluate') {
        const e = params.expression as string;
        if (e === 'window.location.href') return { result: { value: 'https://desk.example.invalid/t/1' } };
        if (e === 'FILE_TARGET') return present ? { result: { type: 'object', subtype: 'node', objectId: 'node-1' } } : { result: { type: 'object', subtype: 'null', value: null } };
        return { result: { value: null } };
      }
      return {};
    },
  };
}

const exec = (provider: any, tool: string, args: Record<string, unknown>) => provider.getHandler(tool)!.execute(args) as Promise<any>;

describe('upload actions', () => {
  let container: Container;
  let root: string;
  let outside: string;

  beforeEach(() => {
    container = createTestContainer();
    process.env.CURUPIRA_SITES_SOURCE = 'bundle';
    root = fs.mkdtempSync(path.join(os.tmpdir(), 'curupira-root-'));
    outside = fs.mkdtempSync(path.join(os.tmpdir(), 'curupira-outside-'));
    process.env.CURUPIRA_UPLOAD_ROOT = root;
  });
  afterEach(() => {
    resetTestContainer(container);
    delete process.env.CURUPIRA_SITES_SOURCE;
    delete process.env.CURUPIRA_UPLOAD_ROOT;
    fs.rmSync(root, { recursive: true, force: true });
    fs.rmSync(outside, { recursive: true, force: true });
  });

  const make = (client: unknown) =>
    new SiteToolProviderFactory().create({
      chromeService: { getCurrentClient: () => client, connect: async () => client },
      logger: container.resolve(LoggerToken),
      validator: container.resolve(ValidatorToken),
      siteBundlePath: writeBundle(),
    } as any);

  const setFiles = (c: ReturnType<typeof fakeClient>) => c.sent.filter((s) => s.method === 'DOM.setFileInputFiles');

  it('refuses to upload without a grant, before touching the page', async () => {
    fs.writeFileSync(path.join(root, 'a.txt'), 'a');
    const c = fakeClient(true);
    const res = await exec(make(c), 'site_act', { site: 'desk', page: 'ticket', control: 'attach', value: path.join(root, 'a.txt') });
    expect(res.success).toBe(false);
    expect(res.error).toMatch(/MUTATES/);
    expect(c.sent).toEqual([]);
  });

  it('refuses a path outside the upload root', async () => {
    const stray = path.join(outside, 'secret.txt');
    fs.writeFileSync(stray, 's');
    const c = fakeClient(true);
    const res = await exec(make(c), 'site_act', { site: 'desk', page: 'ticket', control: 'attach', value: stray, authorized_by: 'yes attach' });
    expect(res.success).toBe(false);
    expect(res.error).toMatch(/outside the upload root/);
    expect(setFiles(c)).toEqual([]);
  });

  it('refuses a symlink inside the root that resolves outside it', async () => {
    const stray = path.join(outside, 'secret.txt');
    fs.writeFileSync(stray, 's');
    const link = path.join(root, 'innocent.txt');
    fs.symlinkSync(stray, link);
    const c = fakeClient(true);
    const res = await exec(make(c), 'site_act', { site: 'desk', page: 'ticket', control: 'attach', value: link, authorized_by: 'yes attach' });
    expect(res.success).toBe(false);
    expect(res.error).toMatch(/outside the upload root/);
    expect(setFiles(c)).toEqual([]);
  });

  it('refuses a missing file, a directory and a relative path', async () => {
    fs.mkdirSync(path.join(root, 'dir'));
    const cases: Array<[string, RegExp]> = [
      [path.join(root, 'missing.txt'), /does not exist/],
      [path.join(root, 'dir'), /not a regular file/],
      ['relative.txt', /not an absolute path/],
    ];
    for (const [value, why] of cases) {
      const c = fakeClient(true);
      const res = await exec(make(c), 'site_act', { site: 'desk', page: 'ticket', control: 'attach', value, authorized_by: 'yes attach' });
      expect(res.success).toBe(false);
      expect(res.error).toMatch(why);
      expect(setFiles(c)).toEqual([]);
    }
  });

  it('sets every resolved path on the located file input and names what it uploaded', async () => {
    fs.writeFileSync(path.join(root, 'a.txt'), 'a');
    fs.mkdirSync(path.join(root, 'sub'));
    fs.writeFileSync(path.join(root, 'sub', 'b.log'), 'b');
    const c = fakeClient(true);
    const value = `${path.join(root, 'a.txt')}\n${path.join(root, 'sub', 'b.log')}\n`;
    const res = await exec(make(c), 'site_act', { site: 'desk', page: 'ticket', control: 'attach', value, authorized_by: 'yes attach' });
    expect(res.success).toBe(true);
    expect(res.data.result).toEqual({ uploaded: ['a.txt', 'b.log'] });
    const real = fs.realpathSync(root);
    expect(setFiles(c)).toEqual([
      { method: 'DOM.setFileInputFiles', params: { files: [path.join(real, 'a.txt'), path.join(real, 'sub', 'b.log')], objectId: 'node-1' } },
    ]);
    const target = c.sent.find((s) => s.method === 'Runtime.evaluate' && s.params.expression === 'FILE_TARGET');
    expect(target!.params.returnByValue).toBe(false);
  });

  it('says the file input is absent rather than uploading somewhere else', async () => {
    fs.writeFileSync(path.join(root, 'a.txt'), 'a');
    const c = fakeClient(false);
    const res = await exec(make(c), 'site_act', { site: 'desk', page: 'ticket', control: 'attach', value: path.join(root, 'a.txt'), authorized_by: 'yes attach' });
    expect(res.success).toBe(false);
    expect(res.error).toMatch(/file input is not on the page/);
    expect(setFiles(c)).toEqual([]);
  });
});
