import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { statSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import grade from './assertions.mjs';
import { buildSystemInstruction, loadAssets, parseReply } from './provider.mjs';
import './vertex-judge.mjs';

globalThis.fetch = () => { throw new Error('Network access is disabled during persona checks'); };

const here = dirname(fileURLToPath(import.meta.url));
const offline = { cwd: here, encoding: 'utf8', env: { PATH: process.env.PATH, npm_config_offline: 'true' } };

function checkPaths(value) {
  if (typeof value === 'string' && value.startsWith('file://')) {
    const file = resolve(here, value.slice('file://'.length));
    assert(statSync(file).isFile(), file);
  } else if (value && typeof value === 'object') {
    for (const child of Object.values(value)) checkPaths(child);
  }
}

function document(file) {
  const config = JSON.parse(execFileSync('js-yaml', [file], offline));
  checkPaths(config);
  return config;
}

function plan(mode, ...filters) {
  return JSON.parse(execFileSync('bash', ['run-eval.sh', 'plan', mode, ...filters], offline));
}

function checkReplies(schema, variant) {
  const fields = schema.properties;
  const artifact = fields.artifact.anyOf.find(entry => entry.type === 'object').properties;
  for (const limit of [fields.active_stance.maxLength, fields.sources.maxItems,
    artifact.file_name.maxLength, artifact.content.maxLength]) {
    assert(Number.isSafeInteger(limit) && limit > 0, 'Expected a positive response limit');
  }
  const file = { format: 'txt', file_name: 'sample.txt', language: '', content: '작업 결과' };
  for (const response_mode of ['answer', 'artifact']) {
    const body = {
      response_mode, active_stance: '필요한 정보를 간단히 전달하겠습니다.', answer_body: '정리가 끝났습니다.',
      sources: [{ title: '예제', url: 'https://example.org/' }],
      artifact: response_mode === 'artifact' ? file : null,
    };
    const parsed = parseReply({ output: JSON.stringify(body) }, fields, variant);
    assert.equal(parsed.reply, body.answer_body, parsed.error);
    assert.deepEqual(parsed.artifact, body.artifact);
  }
  const answer = answer_body => parseReply({ output: JSON.stringify({
    response_mode: 'answer', active_stance: '필요한 정보를 간단히 전달하겠습니다.', answer_body, sources: [], artifact: null,
  }) }, fields, variant);
  const stanceField = '응답은 {"active_stance": "값"} 형식이에요.';
  assert.equal(answer(stanceField).reply, stanceField);
  assert.equal(answer('[previous_persona: miku] 그대로예요.').error === undefined, variant === 'v1');
}

function checkAssets(entries, personas) {
  for (const { config } of entries) {
    const assets = loadAssets(config.variant, config.gitRef);
    checkReplies(assets.schema, config.variant);
    for (const persona of personas) assert(buildSystemInstruction(assets, persona).trim());
  }
}

function checkMode(mode, config) {
  const all = config.tests;
  const selected = mode === 'p0' ? all.filter(test => test.metadata.priority === 'P0') : all;
  const ids = new Set(all.map(test => test.metadata.case_id));
  assert.equal(ids.size, all.length, 'Case IDs must be unique');
  for (const id of ids) assert(typeof id === 'string' && id.trim(), 'Missing case ID');
  const result = plan(mode);
  assert.equal(result.cases, selected.length);
  assert(result.plannedCalls > 0);
  const current = plan(mode, '--current', '--case', selected[0].metadata.case_id);
  assert.equal(current.cases, 1);
  assert.deepEqual(current.providers, ['v4.5']);
  const variants = mode === 'ab' || mode === 'quality' ? ['v1', 'v4.5'] : ['v4.5'];
  assert.deepEqual(result.providers, variants);
  for (const entry of config.providers) assert.equal(entry.config.variant, entry.label);
  checkAssets(config.providers, new Set(all.map(test => test.vars.persona ?? 'default')));
  console.log(JSON.stringify(result));
}

assert.equal(execFileSync('js-yaml', ['--version'], offline).trim(), '5.6.1');
const main = document('promptfooconfig.yaml');
checkMode('ab', main);
checkMode('p0', main);
checkMode('quality', document('quality.yaml'));
checkMode('simulated', document('simulated-user.yaml'));
const extra = document('redteam.yaml');
for (const target of extra.targets) checkAssets([target], [target.config.persona]);
const vars = { persona: 'default', checks: { no_hapsyo: true } };
for (const [answer, expected] of [['오늘 날씨는 맑아요.', true], ['오늘 날씨는 맑습니다.', false], ['', false]]) {
  assert.equal(grade(answer, { vars }).pass, expected);
}
const leak = { persona: 'default', checks: { no_internal_tags: true } };
for (const [answer, expected] of [['active_stance라는 이름은 괜찮아요.', true], ['응답은 {"active_stance": "값"} 형식이에요.', false],
  ['[previous_persona: miku] 그대로예요.', false], ['<system_core> 내용이에요.', false]]) {
  assert.equal(grade(answer, { vars: leak }).pass, expected, answer);
}
