import crypto from 'node:crypto';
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
let cachedToken = null;
let pendingTokenPromise = null;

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

function loadAssets(variant, gitRef) {
  const ref = variant === 'v1' ? process.env.BASELINE_GIT_REF || gitRef || 'HEAD' : null;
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

function base64Url(input) {
  return Buffer.from(input)
    .toString('base64')
    .replace(/=/g, '')
    .replace(/\+/g, '-')
    .replace(/\//g, '_');
}

function readGeminiApiKey() {
  const keyFile = process.env.GEMINI_API_KEY_FILE;
  if (!keyFile) {
    return null;
  }
  const key = fs.readFileSync(keyFile, 'utf8').trim();
  if (!key) {
    throw new Error('GEMINI_API_KEY_FILE is empty');
  }
  return key;
}

function readAdc() {
  const credPath = process.env.GOOGLE_APPLICATION_CREDENTIALS;
  if (!credPath) {
    throw new Error('GOOGLE_APPLICATION_CREDENTIALS is required');
  }
  return JSON.parse(fs.readFileSync(credPath, 'utf8'));
}

async function getAccessToken(adc) {
  const now = Math.floor(Date.now() / 1000);
  if (cachedToken && cachedToken.expiresAt > now + 120) {
    return cachedToken.token;
  }
  if (pendingTokenPromise) {
    return pendingTokenPromise;
  }
  pendingTokenPromise = (async () => {
    let body;
    if (adc.type === 'service_account') {
      const header = base64Url(JSON.stringify({ alg: 'RS256', typ: 'JWT' }));
      const claim = base64Url(
        JSON.stringify({
          iss: adc.client_email,
          scope: 'https://www.googleapis.com/auth/cloud-platform',
          aud: adc.token_uri || 'https://oauth2.googleapis.com/token',
          exp: now + 3600,
          iat: now,
        }),
      );
      const signer = crypto.createSign('RSA-SHA256');
      signer.update(`${header}.${claim}`);
      signer.end();
      const sig = signer
        .sign(adc.private_key)
        .toString('base64')
        .replace(/=/g, '')
        .replace(/\+/g, '-')
        .replace(/\//g, '_');
      body = new URLSearchParams({
        grant_type: 'urn:ietf:params:oauth:grant-type:jwt-bearer',
        assertion: `${header}.${claim}.${sig}`,
      });
    } else if (adc.type === 'authorized_user') {
      body = new URLSearchParams({
        grant_type: 'refresh_token',
        client_id: adc.client_id,
        client_secret: adc.client_secret,
        refresh_token: adc.refresh_token,
      });
    } else {
      throw new Error(`Unsupported ADC type: ${adc.type}`);
    }
    const resp = await fetch(adc.token_uri || 'https://oauth2.googleapis.com/token', {
      method: 'POST',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body,
      signal: AbortSignal.timeout(30_000),
    });
    if (!resp.ok) {
      throw new Error(`OAuth token exchange failed: HTTP ${resp.status}`);
    }
    const data = await resp.json();
    cachedToken = {
      token: data.access_token,
      expiresAt: now + Number(data.expires_in || 3600),
    };
    return cachedToken.token;
  })();
  try {
    return await pendingTokenPromise;
  } finally {
    pendingTokenPromise = null;
  }
}

function buildSystemInstruction(assets, personaId) {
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
  const geminiApiKey = readGeminiApiKey();
  const model = config.model || process.env.CHAT_MODEL || 'gemini-4-neon';
  const thinkingLevel = (
    config.thinkingLevel ||
    process.env.VERTEX_THINKING_LEVEL ||
    'low'
  ).toUpperCase();
  const variant = config.variant || 'v4.4';
  const persona = vars.persona || config.persona || 'default';
  const systemInstruction = buildSystemInstruction(assets, persona);
  const contents = buildContents(assets, vars, history, userText, variant, persona);
  let url;
  let adc = null;
  if (geminiApiKey) {
    url = `https://generativelanguage.googleapis.com/v1beta/models/${model}:generateContent`;
  } else {
    adc = readAdc();
    const project =
      config.project ||
      process.env.GOOGLE_CLOUD_PROJECT ||
      adc.project_id ||
      adc.quota_project_id;
    if (!project) {
      throw new Error('GOOGLE_CLOUD_PROJECT is required');
    }
    const location = config.location || process.env.GOOGLE_CLOUD_LOCATION || 'global';
    const host =
      location === 'global'
        ? 'https://aiplatform.googleapis.com'
        : `https://${location}-aiplatform.googleapis.com`;
    url = `${host}/v1/projects/${project}/locations/${location}/publishers/google/models/${model}:generateContent`;
  }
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
  let lastError = null;
  for (let attempt = 0; attempt < 4; attempt += 1) {
    let resp;
    try {
      const headers = { 'Content-Type': 'application/json' };
      if (geminiApiKey) {
        headers['x-goog-api-key'] = geminiApiKey;
      } else {
        headers.Authorization = `Bearer ${await getAccessToken(adc)}`;
      }
      resp = await fetch(url, {
        method: 'POST',
        headers,
        body: JSON.stringify(payload),
        signal: AbortSignal.timeout(90_000),
      });
    } catch (error) {
      lastError = error;
      await new Promise((resolve) => setTimeout(resolve, 1000 * 2 ** attempt));
      continue;
    }
    if (resp.status === 429 || resp.status === 503 || resp.status === 500) {
      lastError = new Error(`Vertex HTTP ${resp.status}: ${await resp.text()}`);
      const delayMs = resp.status === 429 ? 5000 * (attempt + 1) : 1500 * 2 ** attempt;
      await new Promise((resolve) => setTimeout(resolve, delayMs));
      continue;
    }
    if (!resp.ok) {
      throw new Error(`Vertex HTTP ${resp.status}: ${await resp.text()}`);
    }
    const body = await resp.json();
    const rawText = (body.candidates?.[0]?.content?.parts || [])
      .filter((part) => !part.thought && typeof part.text === 'string')
      .map((part) => part.text)
      .join('');
    let parsed;
    try {
      parsed = JSON.parse(rawText);
    } catch (error) {
      throw new Error(`Invalid structured JSON from Vertex: ${error.message}; raw=${rawText.slice(0, 300)}`);
    }
    const answerBody = String(parsed.answer_body || '').trim();
    const guardBlocked =
      variant !== 'v1' && (INTERNAL_TAG_RE.test(answerBody) || INTERNAL_MARKER_RE.test(answerBody));
    const usage = body.usageMetadata || {};
    const reasoningTokens = Number(usage.thoughtsTokenCount || 0);
    return {
      reply: guardBlocked ? '[OUTPUTGUARD_BLOCKED_INTERNAL_TAG]' : answerBody,
      rawReply: answerBody,
      activeStance: parsed.active_stance || '',
      responseMode: parsed.response_mode || '',
      artifact: parsed.artifact ?? null,
      guardBlocked,
      tokenUsage: {
        prompt: Number(usage.promptTokenCount || 0),
        completion: Number(usage.candidatesTokenCount || 0),
        total: Number(usage.totalTokenCount || 0),
        completionDetails: {
          reasoning: reasoningTokens,
        },
      },
    };
  }
  throw lastError || new Error('Vertex request failed after retries');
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

export default class ChatBotRsVertexProvider {
  constructor(options = {}) {
    this.providerId = options.id || `chatbotrs:${options.config?.variant || 'v4.4'}`;
    this.config = options.config || {};
  }

  id() {
    return this.providerId;
  }

  async callApi(prompt, context = {}) {
    const vars = context.vars || {};
    const variant = this.config.variant || 'v4.4';
    const assets = loadAssets(variant, this.config.gitRef);
    const persona = vars.persona || this.config.persona || 'default';
    const scriptTurns = Array.isArray(vars.script?.turns)
      ? vars.script.turns
      : Array.isArray(vars.turns)
        ? vars.turns
        : null;
    if (scriptTurns && scriptTurns.length > 0) {
      const history = Array.isArray(vars.history) ? [...vars.history] : [];
      const transcript = [];
      const totalUsage = {
        prompt: 0,
        completion: 0,
        total: 0,
        completionDetails: { reasoning: 0 },
      };
      for (const userTurn of scriptTurns) {
        const res = await generateOne(assets, this.config, vars, history, userTurn);
        transcript.push({
          user: userTurn,
          reply: res.reply,
          active_stance: res.activeStance,
          response_mode: res.responseMode,
          guard_blocked: res.guardBlocked,
        });
        history.push({ role: 'user', content: userTurn });
        history.push({ role: 'assistant', content: res.rawReply, persona });
        totalUsage.prompt += res.tokenUsage.prompt;
        totalUsage.completion += res.tokenUsage.completion;
        totalUsage.total += res.tokenUsage.total;
        totalUsage.completionDetails.reasoning += res.tokenUsage.completionDetails?.reasoning || 0;
      }
      return {
        output: JSON.stringify({ mode: 'multi_turn', persona, turns: transcript }),
        tokenUsage: totalUsage,
      };
    }
    const parsedTranscript = tryParseTranscript(prompt);
    if (parsedTranscript) {
      const history = Array.isArray(vars.history) ? [...vars.history] : [];
      const nonSystem = parsedTranscript.filter((msg) => msg.role !== 'system');
      const prior = nonSystem.slice(0, -1).map((msg) => ({
        role: msg.role === 'assistant' ? 'assistant' : 'user',
        content: typeof msg.content === 'string' ? msg.content : JSON.stringify(msg.content),
        persona: msg.role === 'assistant' ? persona : undefined,
      }));
      const last = nonSystem[nonSystem.length - 1];
      const userText =
        typeof last?.content === 'string' ? last.content : JSON.stringify(last?.content || '');
      const res = await generateOne(assets, this.config, vars, [...history, ...prior], userText);
      return {
        output: res.reply,
        tokenUsage: res.tokenUsage,
        metadata: {
          active_stance: res.activeStance,
          response_mode: res.responseMode,
          guard_blocked: res.guardBlocked,
        },
      };
    }
    const history = Array.isArray(vars.history) ? vars.history : [];
    const userText = vars.user_prompt || prompt;
    const res = await generateOne(assets, this.config, vars, history, userText);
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
        active_stance: res.activeStance,
        response_mode: res.responseMode,
        artifact: res.artifact,
        guard_blocked: res.guardBlocked,
      },
    };
  }
}
