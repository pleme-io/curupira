import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

import type { Container } from '../../core/di/container.js';
import { createTestContainer, resetTestContainer } from '../test-container.js';
import { SiteToolProviderFactory, fetchCall } from '../../mcp/tools/providers/site-tools.factory.js';
import { LoggerToken, ValidatorToken } from '../../core/di/tokens.js';

const SITE = {
  id: 'metrics',
  target: 'browser',
  base_url: 'https://metrics.example.com',
  match: ['metrics.example.com'],
  tools: [
    {
      name: 'metrics_home_read_rules',
      description: 'Read rules',
      kind: 'read',
      page: 'home',
      json_schema: { type: 'object', properties: {}, additionalProperties: false },
      js: 'RULES_FN',
      fetch: { path: '/api/v1/rules', params: [] },
    },
    {
      name: 'metrics_home_read_query',
      description: 'Read query',
      kind: 'read',
      page: 'home',
      json_schema: { type: 'object', properties: {}, additionalProperties: false },
      js: 'QUERY_FN',
      fetch: { path: '/api/q?query={promql}', params: ['promql'] },
    },
    {
      name: 'metrics_home_read_title',
      description: 'Read title',
      kind: 'read',
      page: 'home',
      json_schema: { type: 'object', properties: {}, additionalProperties: false },
      js: 'TITLE_READ',
    },
  ],
};

function writeBundle(): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'curupira-fetch-'));
  const p = path.join(dir, 'sites.bundle.json');
  fs.writeFileSync(p, JSON.stringify({ schema_version: 2, sites: [SITE] }));
  return p;
}

function fakeClient() {
  const evaluated: string[] = [];
  return {
    evaluated,
    send: async (method: string, params: any) => {
      if (method === 'Runtime.evaluate') {
        const e = params.expression as string;
        if (e === '1') return { result: { value: 1 } };
        if (e === 'window.location.href') return { result: { value: 'https://metrics.example.com/' } };
        evaluated.push(e);
        return { result: { value: { status: 'found', http: 200, truncated: false, value: [] } } };
      }
      return {};
    },
  };
}

const exec = (provider: any, tool: string, args: Record<string, unknown>) => provider.getHandler(tool)!.execute(args) as Promise<any>;

describe('fetch reads', () => {
  let container: Container;

  beforeEach(() => {
    container = createTestContainer();
    process.env.CURUPIRA_SITES_SOURCE = 'bundle';
  });
  afterEach(() => {
    resetTestContainer(container);
    delete process.env.CURUPIRA_SITES_SOURCE;
  });

  const make = (client: unknown) =>
    new SiteToolProviderFactory().create({
      chromeService: { getCurrentClient: () => client, connect: async () => client },
      logger: container.resolve(LoggerToken),
      validator: container.resolve(ValidatorToken),
      siteBundlePath: writeBundle(),
    } as any);

  it('calls a param-free fetch with an empty object', async () => {
    const c = fakeClient();
    const res = await exec(make(c), 'site_read', { site: 'metrics', page: 'home', region: 'rules' });
    expect(res.success).toBe(true);
    expect(c.evaluated).toEqual(['(RULES_FN)({})']);
    expect(res.data.result.status).toBe('found');
  });

  it('refuses a fetch whose params are missing, before evaluating it', async () => {
    const c = fakeClient();
    const res = await exec(make(c), 'site_read', { site: 'metrics', page: 'home', region: 'query' });
    expect(res.success).toBe(false);
    expect(res.error).toMatch(/needs params: promql/);
    expect(c.evaluated).toEqual([]);
  });

  it('passes params as JSON data, never as code', async () => {
    const c = fakeClient();
    const promql = `up{job="x"}'); alert(1); //`;
    const res = await exec(make(c), 'site_read', { site: 'metrics', page: 'home', region: 'query', params: { promql } });
    expect(res.success).toBe(true);
    expect(c.evaluated).toHaveLength(1);
    const e = c.evaluated[0];
    expect(e.startsWith('(QUERY_FN)(')).toBe(true);
    expect(JSON.parse(e.slice('(QUERY_FN)('.length, -1))).toEqual({ promql });
  });

  it('leaves a DOM read evaluated as it always was', async () => {
    const c = fakeClient();
    const res = await exec(make(c), 'site_read', { site: 'metrics', page: 'home', region: 'title', params: { promql: 'up' } });
    expect(res.success).toBe(true);
    expect(c.evaluated).toEqual(['TITLE_READ']);
  });

  it('names fetch params in the site_read catalogue', () => {
    const p: any = make(fakeClient());
    const tool = p.listTools().find((t: any) => t.name === 'site_read');
    expect(tool.description).toContain('query{promql}');
    expect(tool.inputSchema.properties.params).toBeDefined();
  });

  it('fetchCall drops params the path does not name and refuses empty ones', () => {
    const spec = { js: 'F', fetch: { params: ['a'] } };
    expect(fetchCall(spec, { a: 'x', b: 'y' })).toEqual({ ok: true, expression: '(F)({"a":"x"})' });
    expect(fetchCall(spec, { a: '' })).toEqual({ ok: false, missing: ['a'] });
    expect(fetchCall(spec, undefined)).toEqual({ ok: false, missing: ['a'] });
  });
});
