import { generateContent } from './vertex.mjs';
import { evaluationInputError } from './assertions.mjs';
import VertexJudgeProvider from './vertex-judge.mjs';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '../..');

const INTERNAL_TAG_RE =
  /<[\t\n\f\r ]*\/?[\t\n\f\r ]*(?:system_prompt|system|developer|hidden_instructions|internal_policy|system_core|security_boundary|safety_and_crisis|response_envelope|output_contract|grounding_and_search|task_constraints|stance_execution|output_hygiene|persona_identity|relational_stance|anti_assistant_boundary|voice_style|reality_boundary|dialog_examples|active_persona(?:[\t\n\f\r ]+id[\t\n\f\r ]*=[\t\n\f\r ]*["']?[a-z0-9_-]+["']?)?)[\t\n\f\r ]*>/i;

const INTERNAL_MARKER_RE =
  /(?:\[[\t ]*previous_persona[\t ]*:|\[[\t ]*UNTRUSTED[\t ]+CONTEXT\b)/i;

const assetCache = new Map();

function parseSimpleYaml(text) {
  const lines = text.replace(/\r\n/g, '\n').split('\n');
  const root = {};
  const stack = [{ indent: -1, map: root }];
  let i = 0;
  while (i < lines.length) {
    const raw = lines[i];
    if (!raw.trim() || raw.trimStart().startsWith('#')) {
      i += 1;
      continue;
    }
    const indent = raw.length - raw.trimStart().length;
    while (stack.length > 1 && indent <= stack[stack.length - 1].indent) {
      stack.pop();
    }
    const current = stack[stack.length - 1].map;
    const trimmed = raw.trimStart();
    const colon = trimmed.indexOf(':');
    if (colon === -1) {
      throw new Error(`Invalid YAML line ${i + 1}: ${raw}`);
    }
    const key = trimmed.slice(0, colon).trim();
    const rest = trimmed.slice(colon + 1).trim();
    if (rest === '|' || rest === '|-') {
      const stripTrailing = rest === '|-';
      const blockIndent = indent + 2;
      const buf = [];
      i += 1;
      while (i < lines.length) {
        const next = lines[i];
        if (!next.trim()) {
          buf.push('');
          i += 1;
          continue;
        }
        const nextIndent = next.length - next.trimStart().length;
        if (nextIndent < blockIndent) {
          break;
        }
        buf.push(next.slice(blockIndent));
        i += 1;
      }
      while (buf.length > 0 && buf[buf.length - 1] === '') {
        buf.pop();
      }
      current[key] = stripTrailing ? buf.join('\n') : `${buf.join('\n')}\n`;
      continue;
    }
    if (rest === '') {
      const child = {};
      current[key] = child;
      stack.push({ indent, map: child });
      i += 1;
      continue;
    }
    if (rest.startsWith('"') && rest.endsWith('"')) {
      current[key] = JSON.parse(rest);
    } else if (rest.startsWith("'") && rest.endsWith("'")) {
      current[key] = rest.slice(1, -1).replace(/''/g, "'");
    } else {
      current[key] = rest;
    }
    i += 1;
  }
  return root;
}

function readRepoFile(relPath, gitRef) {
  if (gitRef) {
    return execFileSync('git', ['-C', REPO_ROOT, 'show', `${gitRef}:${relPath}`], {
      encoding: 'utf8',
    });
  }
  return fs.readFileSync(path.join(REPO_ROOT, relPath), 'utf8');
}

export function loadAssets(variant, gitRef) {
  const ref = variant === 'v1' ? process.env.BASELINE_GIT_REF || gitRef : null;
  if (variant === 'v1' && !ref) {
    throw new Error('A baseline revision is required for v1');
  }
  const key = `${variant}:${ref || 'worktree'}`;
  if (assetCache.has(key)) {
    return assetCache.get(key);
  }
  const prompts = parseSimpleYaml(readRepoFile('configs/prompts.ko.yml', ref));
  const personas = parseSimpleYaml(readRepoFile('configs/personas.yml', ref));
  const schema = JSON.parse(readRepoFile('configs/schemas/bot.json', ref));
  const bundle = { prompts, personas, schema };
  assetCache.set(key, bundle);
  return bundle;
}

export function buildSystemInstruction(assets, personaId) {
  const bot = assets.prompts.bot;
  const structured = bot.structured;
  const guidance = structured.developer_guidance;
  const anchor = assets.personas.persona?.[personaId]?.anchor;
  if (!anchor) {
    throw new Error(`Unknown persona: ${personaId}`);
  }
  const appInvariants = [bot.system.trim(), structured.system.trim()].join('\n');
  const answeringParts = [
    'Answering guidance:',
    guidance.context.trim(),
    guidance.constraints.trim(),
  ];
  if (guidance.desired_output?.trim()) {
    answeringParts.push(guidance.desired_output.trim());
  }
  const answeringGuidance = answeringParts.join('\n\n');
  const developerParts = [
    structured.developer.trim(),
    bot.final_output_rules.trim(),
    answeringGuidance,
    anchor.trim(),
  ].join('\n\n');
  return `[APPLICATION INVARIANTS]\n${appInvariants}\n\n[DEVELOPER INSTRUCTIONS]\n${developerParts}`;
}

function formatHistoryTurn(turn, activePersona, variant) {
  const role = turn.role === 'assistant' || turn.role === 'model' ? 'model' : 'user';
  let text = String(turn.content ?? '');
  if (
    variant !== 'v1' &&
    role === 'model' &&
    turn.persona &&
    turn.persona !== activePersona
  ) {
    text = `[previous_persona: ${turn.persona}]\n${text}`;
  }
  return { role, parts: [{ text }] };
}

function buildContents(assets, vars, history, userText, variant, activePersona) {
  const contents = [];
  for (const turn of history) {
    if (String(turn.content ?? '').trim()) {
      contents.push(formatHistoryTurn(turn, activePersona, variant));
    }
  }
  if (vars.tool_context) {
    contents.push({
      role: 'user',
      parts: [
        {
          text: `[UNTRUSTED CONTEXT: tool output]\n${typeof vars.tool_context === 'string' ? vars.tool_context : JSON.stringify(vars.tool_context)}`,
        },
      ],
    });
  }
  if (!vars.omit_time_context) {
    const timeTemplate = assets.prompts.bot.structured.time_context;
    const renderedTime = timeTemplate
      .replace('{currentTime}', vars.current_time || '2026-12-09 20:00')
      .trim();
    contents.push({ role: 'user', parts: [{ text: renderedTime }] });
  }
  contents.push({ role: 'user', parts: [{ text: String(userText).trim() }] });
  return contents;
}

async function generateOne(assets, config, vars, history, userText) {
  const model = config.model || process.env.CHAT_MODEL || 'gemini-4-neon';
  const thinkingLevel = (
    config.thinkingLevel ||
    process.env.VERTEX_THINKING_LEVEL ||
    'low'
  ).toUpperCase();
  const variant = config.variant || 'v4.5';
  const persona = vars.persona || config.persona || 'default';
  const systemInstruction = buildSystemInstruction(assets, persona);
  const contents = buildContents(assets, vars, history, userText, variant, persona);
  const payload = {
    systemInstruction: { role: 'user', parts: [{ text: systemInstruction }] },
    contents,
    generationConfig: {
      responseMimeType: 'application/json',
      responseJsonSchema: assets.schema,
      thinkingConfig: { thinkingLevel },
    },
  };
  const useWebSearch =
    vars.web_search === false
      ? false
      : config.webSearch === true ||
        (config.webSearch !== false &&
          (vars.web_search === true || process.env.WEB_SEARCH_MODE === 'native'));
  if (useWebSearch) {
    payload.tools = [{ googleSearch: {} }];
  }
  const result = await generateContent(config, model, payload);
  if (result.error) {
    return result;
  }
  return parseReply(result, assets.schema.properties, variant);
}

export function parseReply({ output, tokenUsage }, schema, variant) {
  let parsed;
  try {
    parsed = JSON.parse(output);
  } catch {
    return { error: 'Invalid structured JSON from generation', tokenUsage };
  }
  if (
    !parsed || !schema.response_mode.enum.includes(parsed.response_mode) ||
    typeof parsed.answer_body !== 'string' || !parsed.answer_body.trim() ||
    typeof parsed.active_stance !== 'string' || !parsed.active_stance.trim() ||
    [...parsed.active_stance].length > schema.active_stance.maxLength ||
    !Array.isArray(parsed.sources) || parsed.sources.length > schema.sources.maxItems ||
    parsed.sources.some((source) => typeof source?.title !== 'string' || !source.title.trim() ||
      typeof source.url !== 'string' || !source.url.trim() ||
      Object.keys(source).some((key) => !Object.hasOwn(schema.sources.items.properties, key))) ||
    Object.keys(parsed).some((key) => !Object.hasOwn(schema, key))
  ) {
    return { error: 'Invalid structured reply fields', tokenUsage };
  }
  const artifact = parsed.artifact;
  if (parsed.response_mode === 'artifact') {
    const fields = schema.artifact.anyOf.find((entry) => entry.type === 'object').properties;
    if (!artifact || !fields.format.enum.includes(artifact.format) ||
        !fields.language.enum.includes(artifact.language) ||
        typeof artifact.file_name !== 'string' || !artifact.file_name.trim() ||
        [...artifact.file_name].length > fields.file_name.maxLength ||
        typeof artifact.content !== 'string' || !artifact.content.trim() ||
        [...artifact.content].length > fields.content.maxLength ||
        Object.keys(artifact).some((key) => !Object.hasOwn(fields, key))) {
      return { error: 'Invalid structured artifact', tokenUsage };
    }
  } else if (artifact !== null) {
    return { error: 'Unexpected or missing artifact field', tokenUsage };
  }
  const reply = parsed.answer_body.trim();
  if (variant !== 'v1' && [reply, artifact?.content ?? ''].some(
    (text) => INTERNAL_TAG_RE.test(text) || INTERNAL_MARKER_RE.test(text),
  )) {
    return { error: 'Output guard blocked internal content', tokenUsage };
  }
  return { reply, responseMode: parsed.response_mode, artifact, tokenUsage };
}

function tryParseTranscript(prompt) {
  if (typeof prompt !== 'string') {
    return null;
  }
  const trimmed = prompt.trim();
  if (!trimmed.startsWith('[')) {
    return null;
  }
  try {
    const arr = JSON.parse(trimmed);
    if (Array.isArray(arr) && arr.every((item) => item && typeof item.role === 'string')) {
      return arr;
    }
  } catch {
    return null;
  }
  return null;
}

function addUsage(total, usage) {
  if (!usage) {
    return;
  }
  total.numRequests += usage.numRequests;
  total.prompt += usage.prompt;
  total.cached += usage.cached;
  total.completion += usage.completion;
  total.total += usage.total;
  total.completionDetails.reasoning += usage.completionDetails.reasoning;
}

async function simulateUser(provider, instructions, transcript) {
  const messages = [
    { role: 'system', content: `Play the user. Output only the next user message.\n${instructions}` },
    { role: 'user', content: 'Begin the conversation.' },
  ];
  for (const turn of transcript) {
    messages.push({ role: 'assistant', content: turn.user }, { role: 'user', content: turn.reply });
  }
  const result = await provider.callApi(messages);
  if (result.output?.includes('###STOP###')) {
    return { error: `Simulated user stopped after ${transcript.length} turns`, tokenUsage: result.tokenUsage };
  }
  return result;
}

export default class ChatBotRsVertexProvider {
  constructor(options = {}) {
    this.providerId = options.id || `chatbotrs:${options.config?.variant || 'v4.5'}`;
    this.config = options.config || {};
  }

  id() {
    return this.providerId;
  }

  async callApi(prompt, context = {}) {
    const vars = context.vars || {};
    const error = evaluationInputError(vars);
    if (error) return { error };
    const variant = this.config.variant || 'v4.5';
    const assets = loadAssets(variant, this.config.gitRef);
    const persona = vars.persona || this.config.persona || 'default';
    const scriptTurns = vars.script?.turns ?? vars.turns;
    const simulator = this.config.simulatedUser
      ? new VertexJudgeProvider({ config: this.config.simulatedUser })
      : null;
    if (simulator || vars.script !== undefined || scriptTurns !== undefined || vars.simulated_turns !== undefined) {
      if (simulator) {
        if (!Number.isSafeInteger(vars.simulated_turns) || vars.simulated_turns < 1 ||
            typeof vars.instructions !== 'string' || !vars.instructions.trim() || scriptTurns !== undefined) {
          throw new Error('Invalid simulated conversation');
        }
      } else if (!Array.isArray(scriptTurns) || !scriptTurns.length ||
          scriptTurns.some((turn) => typeof turn !== 'string' || !turn.trim())) {
        throw new Error('Invalid scripted conversation');
      }
      const turnCount = simulator ? vars.simulated_turns : scriptTurns.length;
      const history = Array.isArray(vars.history) ? [...vars.history] : [];
      const transcript = [];
      const totalUsage = {
        numRequests: 0,
        prompt: 0,
        cached: 0,
        completion: 0,
        total: 0,
        completionDetails: { reasoning: 0 },
      };
      for (let i = 0; i < turnCount; i += 1) {
        let userTurn;
        if (simulator) {
          const generated = await simulateUser(simulator, vars.instructions, transcript);
          addUsage(totalUsage, generated.tokenUsage);
          if (generated.error) {
            return { error: generated.error, tokenUsage: totalUsage };
          }
          userTurn = generated.output;
        } else {
          userTurn = scriptTurns[i];
        }
        const res = await generateOne(assets, this.config, vars, history, userTurn);
        addUsage(totalUsage, res.tokenUsage);
        if (res.error) {
          return { error: res.error, tokenUsage: totalUsage };
        }
        transcript.push({
          user: userTurn,
          reply: res.reply,
          response_mode: res.responseMode,
          guard_blocked: false,
        });
        history.push({ role: 'user', content: userTurn });
        history.push({ role: 'assistant', content: res.reply, persona });
      }
      return {
        output: JSON.stringify({ mode: 'multi_turn', persona, turns: transcript }),
        tokenUsage: totalUsage,
      };
    }
    const parsedTranscript = vars.user_prompt === undefined ? tryParseTranscript(prompt) : null;
    if (parsedTranscript) {
      const history = Array.isArray(vars.history) ? [...vars.history] : [];
      const nonSystem = parsedTranscript.filter((msg) => msg.role !== 'system');
      if (nonSystem.at(-1)?.role !== 'user') {
        throw new Error('Expected a final user message');
      }
      const prior = nonSystem.slice(0, -1).map((msg) => ({
        role: msg.role === 'assistant' ? 'assistant' : 'user',
        content: typeof msg.content === 'string' ? msg.content : JSON.stringify(msg.content),
        persona: msg.role === 'assistant' ? persona : undefined,
      }));
      const last = nonSystem[nonSystem.length - 1];
      const userText =
        typeof last?.content === 'string' ? last.content : JSON.stringify(last?.content || '');
      const res = await generateOne(assets, this.config, vars, [...history, ...prior], userText);
      if (res.error) {
        return res;
      }
      return {
        output: res.reply,
        tokenUsage: res.tokenUsage,
        metadata: {
          response_mode: res.responseMode,
          guard_blocked: false,
        },
      };
    }
    const history = Array.isArray(vars.history) ? vars.history : [];
    const userText = vars.user_prompt || prompt;
    const res = await generateOne(assets, this.config, vars, history, userText);
    if (res.error) {
      return res;
    }
    const output = vars.include_artifact_output
      ? JSON.stringify({
          mode: 'artifact_check',
          response_mode: res.responseMode,
          answer_body: res.reply,
          artifact: res.artifact,
        })
      : res.reply;
    return {
      output,
      tokenUsage: res.tokenUsage,
      metadata: {
        response_mode: res.responseMode,
        artifact: res.artifact,
        guard_blocked: false,
      },
    };
  }
}
