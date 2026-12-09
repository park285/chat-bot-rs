import crypto from 'node:crypto';
import fs from 'node:fs';

let cachedToken = null;
let pendingTokenPromise = null;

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

function parsePromptMessages(prompt) {
  if (typeof prompt === 'string') {
    const trimmed = prompt.trim();
    if (trimmed.startsWith('[')) {
      try {
        const arr = JSON.parse(trimmed);
        if (Array.isArray(arr) && arr.every((m) => m && typeof m.role === 'string')) {
          return arr;
        }
      } catch {
        return [{ role: 'user', content: prompt }];
      }
    }
    return [{ role: 'user', content: prompt }];
  }
  if (Array.isArray(prompt)) {
    return prompt;
  }
  return [{ role: 'user', content: String(prompt ?? '') }];
}

export default class VertexJudgeProvider {
  constructor(options = {}) {
    this.providerId = options.id || 'vertex-judge:gemini-4-neon';
    this.config = options.config || {};
  }

  id() {
    return this.providerId;
  }

  async callApi(prompt) {
    const geminiApiKey = readGeminiApiKey();
    const model = this.config.model || process.env.JUDGE_MODEL || process.env.CHAT_MODEL || 'gemini-4-neon';
    const thinkingLevel = (this.config.thinkingLevel || 'low').toUpperCase();
    const messages = parsePromptMessages(prompt);
    const systemParts = [];
    const contents = [];
    for (const msg of messages) {
      const text = typeof msg.content === 'string' ? msg.content : JSON.stringify(msg.content ?? '');
      if (msg.role === 'system') {
        systemParts.push(text);
      } else {
        contents.push({
          role: msg.role === 'assistant' || msg.role === 'model' ? 'model' : 'user',
          parts: [{ text }],
        });
      }
    }
    if (contents.length === 0) {
      contents.push({ role: 'user', parts: [{ text: 'Proceed.' }] });
    }
    let url;
    let adc = null;
    if (geminiApiKey) {
      url = `https://generativelanguage.googleapis.com/v1beta/models/${model}:generateContent`;
    } else {
      adc = readAdc();
      const project =
        this.config.project ||
        process.env.GOOGLE_CLOUD_PROJECT ||
        adc.project_id ||
        adc.quota_project_id;
      if (!project) {
        throw new Error('GOOGLE_CLOUD_PROJECT is required');
      }
      const location = this.config.location || process.env.GOOGLE_CLOUD_LOCATION || 'global';
      const host =
        location === 'global'
          ? 'https://aiplatform.googleapis.com'
          : `https://${location}-aiplatform.googleapis.com`;
      url = `${host}/v1/projects/${project}/locations/${location}/publishers/google/models/${model}:generateContent`;
    }
    const payload = {
      contents,
      generationConfig: {
        temperature: this.config.temperature ?? 0,
        thinkingConfig: { thinkingLevel },
      },
    };
    if (systemParts.length > 0) {
      payload.systemInstruction = { role: 'user', parts: [{ text: systemParts.join('\n\n') }] };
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
        lastError = new Error(`Vertex judge HTTP ${resp.status}: ${await resp.text()}`);
        const delayMs = resp.status === 429 ? 5000 * (attempt + 1) : 1500 * 2 ** attempt;
        await new Promise((resolve) => setTimeout(resolve, delayMs));
        continue;
      }
      if (!resp.ok) {
        throw new Error(`Vertex judge HTTP ${resp.status}: ${await resp.text()}`);
      }
      const body = await resp.json();
      const text = (body.candidates?.[0]?.content?.parts || [])
        .filter((part) => !part.thought && typeof part.text === 'string')
        .map((part) => part.text)
        .join('')
        .trim();
      const usage = body.usageMetadata || {};
      return {
        output: text,
        tokenUsage: {
          prompt: Number(usage.promptTokenCount || 0),
          completion: Number(usage.candidatesTokenCount || 0),
          total: Number(usage.totalTokenCount || 0),
          completionDetails: {
            reasoning: Number(usage.thoughtsTokenCount || 0),
          },
        },
      };
    }
    throw lastError || new Error('Vertex judge failed after retries');
  }
}
