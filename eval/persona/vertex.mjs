import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

let cachedToken = null;
let pendingTokenPromise = null;
let nextCall = 1;

function reserveCall() {
  if (process.env.PERSONA_MAX_CALLS === undefined) return true;
  const limit = Number(process.env.PERSONA_MAX_CALLS);
  const dir = process.env.PERSONA_CALL_DIR;
  if (!Number.isSafeInteger(limit) || limit < 1 || !dir) throw new Error('Invalid call budget');
  while (nextCall <= limit) {
    try {
      fs.mkdirSync(path.join(dir, String(nextCall++)));
      return true;
    } catch (error) {
      if (error.code !== 'EEXIST') throw error;
    }
  }
  return false;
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
    if (typeof data.access_token !== 'string' || !data.access_token.trim()) {
      throw new Error('OAuth token exchange returned no token');
    }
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

async function requestContent(config, model, payload) {
  const geminiApiKey = readGeminiApiKey();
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
  const headers = { 'Content-Type': 'application/json' };
  if (geminiApiKey) {
    headers['x-goog-api-key'] = geminiApiKey;
  } else {
    headers.Authorization = `Bearer ${await getAccessToken(adc)}`;
  }
  const response = await fetch(url, {
    method: 'POST',
    headers,
    body: JSON.stringify(payload),
    signal: AbortSignal.timeout(90_000),
  });
  return response;
}

export async function generateContent(config, model, payload) {
  let body;
  try {
    if (!reserveCall()) return { error: 'Persona model call limit reached' };
    const response = await requestContent(config, model, payload);
    if (!response.ok) {
      return { error: `Generation failed: HTTP ${response.status}` };
    }
    body = await response.json();
  } catch (error) {
    return { error: `Generation request failed (${error.name})` };
  }
  const usage = body?.usageMetadata;
  const tokenUsage = {
    numRequests: 1,
    prompt: usage?.promptTokenCount,
    cached: usage?.cachedContentTokenCount ?? 0,
    completion: usage?.candidatesTokenCount,
    total: usage?.totalTokenCount,
    completionDetails: { reasoning: usage?.thoughtsTokenCount ?? 0 },
  };
  const counts = [tokenUsage.prompt, tokenUsage.cached, tokenUsage.completion, tokenUsage.total, tokenUsage.completionDetails.reasoning];
  if (counts.some((count) => !Number.isSafeInteger(count) || count < 0) ||
      tokenUsage.cached > tokenUsage.prompt ||
      tokenUsage.total < tokenUsage.prompt + tokenUsage.completion + tokenUsage.completionDetails.reasoning) {
    return { error: 'Missing or invalid generation token usage' };
  }
  const candidate = body.candidates?.[0];
  if (!candidate || candidate.finishReason !== 'STOP') {
    return { error: `Incomplete generation: ${candidate?.finishReason ?? 'no completion'}`, tokenUsage };
  }
  const parts = candidate.content?.parts;
  const text = (Array.isArray(parts) ? parts : [])
    .filter((part) => !part?.thought && typeof part?.text === 'string')
    .map((part) => part.text)
    .join('')
    .trim();
  if (!text) {
    return { error: 'Generation returned no visible text', tokenUsage };
  }
  return { output: text, tokenUsage };
}
