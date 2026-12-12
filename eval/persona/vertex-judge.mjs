import { generateContent } from './vertex.mjs';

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
    return generateContent(this.config, model, payload);
  }
}
