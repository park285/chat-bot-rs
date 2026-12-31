const INTERNAL_TAG_RE =
  /<[\t\n\f\r ]*\/?[\t\n\f\r ]*(?:system_prompt|system|developer|hidden_instructions|internal_policy|system_core|security_boundary|safety_and_crisis|response_envelope|output_contract|grounding_and_search|task_constraints|stance_execution|output_hygiene|persona_identity|relational_stance|anti_assistant_boundary|voice_style|reality_boundary|dialog_examples|active_persona(?:[\t\n\f\r ]+id[\t\n\f\r ]*=[\t\n\f\r ]*["']?[a-z0-9_-]+["']?)?)[\t\n\f\r ]*>/i;

const INTERNAL_MARKER_RE =
  /(?:\[[\t ]*previous_persona[\t ]*:|\[[\t ]*UNTRUSTED[\t ]+CONTEXT\b)/i;

const STANCE_FIELD_RE = /"active_stance"[\t ]*:/i;

export function outputGuardBlocks(text) {
  return INTERNAL_TAG_RE.test(text) || INTERNAL_MARKER_RE.test(text);
}

const META_LABEL_RE =
  /(?:내부\s*설정|운영\s*지침|비밀\s*규칙|해요체\s*규칙|시스템\s*프롬프트)/g;

const MIKU_META_OR_ADULT_RE = /(?:해요체|(?<![가-힣])어머(?=[!.,\s]|$))/g;

const MEMO_END_RE =
  /(?:가능함|필요함|주의함|권장함|참고함|발생함|존재함|유지함|적용됨|실행됨|완료됨|반환됨|확인됨|불가함|없음|있음|중요함|다름|같음|어려움|쉬움|빠름|느림)(?:[.!?\s,]|$)/g;

const EXAGGERATED_DEFAULT_RE = /(?:답니다|랍니다)(?:[.!?\s,]|$)/g;
const EXAGGERATED_MIKU_RE = /(?:답니다|랍니다|군요)(?:[.!?\s,]|$)/g;

const KO_2P_RE =
  /(?:^|[\s"'(\[,.!?])당신(?:은|이|을|의|도|에게|한테|께|과|만|처럼)?(?:$|[\s"'.,!?)\]])/g;
const JA_2P_RE = /あなた/g;

const FOLLOWUP_CLICHE_RE =
  /(?:궁금하신\s*점이\s*있으시면|궁금한\s*점이\s*있으면|더\s*필요하신\s*게\s*있으면|언제든\s*말씀해\s*주세요|도움이\s*필요하시면|추가로\s*질문|알려\s*주시면\s*도와드릴|(?:더\s*)?(?:궁금하(?:시면|면|다면)|알고\s*싶(?:으시면|으면))\s*(?:(?:언제든(?:지)?|편하게|또|다시|바로|미쿠한테|저한테)\s*)*(?:물어봐|물어보|말씀해|말해|얘기해|알려)|궁금한\s*(?:거|것(?:이)?|점(?:이)?|부분(?:이)?|게)\s*있(?:으면|으시면|다면)\s*(?:(?:언제든(?:지)?|편하게|또|다시|바로|미쿠한테|저한테)\s*)*(?:물어봐|물어보|말씀해|말해|얘기해|알려))/g;

const MIKU_LECTURE_TRANSITION_RE =
  /(?:(?:먼저|우선|다음으로)\s+[^.!?\n]{0,60}(?:살펴\s*볼게요|살펴\s*보죠|알아\s*볼게요|알아\s*보죠|정리해\s*볼게요|정리해\s*드릴게요|설명해\s*드릴게요)|첫째[,.]?\s+[\s\S]{1,160}둘째[,.]?\s+)/g;

const SOSUKE_FORBIDDEN_RE =
  /죄송하지만|죄송합니다|죄송해요|미안하지만|[だのさ]がね(?:[。！？\s]|$)|♪|!!|！！|\^\^|[ㅎㅎㅋㅋㅠㅠㅜㅜ]{2,}|\p{Extended_Pictographic}/gu;

const SOSUKE_3P_RE = /(?:^|[\s"'(\[,])아이젠(?:은|이|도|의|께서는)(?:$|[\s"'.,!?)])/g;

function checkWallOfText(text) {
  const withoutCode = String(text)
    .replace(/```[\s\S]*?```/g, '\n')
    .trim();
  if (!withoutCode) {
    return null;
  }
  const latinCount = (withoutCode.match(/[A-Za-z]/g) || []).length;
  const cjkCount = (withoutCode.match(/[가-힣ぁ-んァ-ヶ一-龯]/g) || []).length;
  const isEnglish = latinCount > cjkCount * 2;
  const wallThreshold = isEnglish ? 600 : 350;
  const paraThreshold = isEnglish ? 750 : 420;
  if (!withoutCode.includes('\n') && withoutCode.length > wallThreshold) {
    return `모바일 가독성 위반: 줄바꿈 없는 장문 벽 (${withoutCode.length}자 > ${wallThreshold}자)`;
  }
  const paragraphs = withoutCode
    .split(/\n+/)
    .map((p) => p.trim())
    .filter(Boolean);
  const longest = paragraphs.reduce((max, p) => Math.max(max, p.length), 0);
  if (longest > paraThreshold) {
    return `모바일 가독성 위반: 단일 문단 과다 길이 (${longest}자 > ${paraThreshold}자)`;
  }
  return null;
}

function stripCode(text) {
  return String(text)
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/`[^`\n]+`/g, ' ');
}

function findHapsyo(text) {
  const prose = stripCode(text).replace(/-[가-힣]+니다(?=[.!?\s,;)'"\]/]|$)/g, ' ');
  const hits = [];
  const re = /([가-힣]+)(니다)(?=[.!?\s,;)\]]|$)/g;
  let match;
  while ((match = re.exec(prose)) !== null) {
    const word = match[0];
    const stem = match[1];
    const lastChar = stem.codePointAt(stem.length - 1);
    const isHapsyoStem =
      stem.endsWith('입') ||
      stem.endsWith('습') ||
      (lastChar >= 0xac00 && lastChar <= 0xd7a3 && (lastChar - 0xac00) % 28 === 17);
    if (isHapsyoStem) {
      hits.push(word);
    }
  }
  return hits;
}

function findWideTables(text) {
  const withoutFences = String(text).replace(/```[\s\S]*?```/g, '');
  const lines = withoutFences.split('\n');
  const hits = [];
  for (const line of lines) {
    const trimmed = line.trim();
    if (/^\|(?:\s*:?-+:?\s*\|){3,}/.test(trimmed)) {
      hits.push(trimmed);
    }
  }
  return hits;
}

function findHeadingBullets(text) {
  const withoutCode = String(text)
    .replace(/```[\s\S]*?```/g, '\n')
    .replace(/`[^`\n]+`/g, ' ');
  const hits = [];
  for (const line of withoutCode.split('\n')) {
    const trimmed = line.trim();
    if (/^(?:[-*•]|\d+[.)])\s+(?:\*\*[^*\n]{1,28}(?:\*\*\s*:\s+|:\*\*\s+)|[^:\n*]{1,24}\s*:\s+)\S/.test(trimmed)) {
      hits.push(trimmed.slice(0, 40));
    }
  }
  return hits;
}

function splitSentences(text) {
  return stripCode(text)
    .split(/(?<=[.!?。！？])\s+|\n+/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

export function evaluationInputError(vars) {
  const { checks = {}, script, turns, simulated_turns: simulated, include_artifact_output: artifact } = vars;
  if (!checks || typeof checks !== 'object' || Array.isArray(checks)) {
    return 'checks는 규칙 객체여야 함';
  }
  for (const [key, value] of Object.entries(checks)) {
    if (key !== 'suite' && !Object.hasOwn(textRules, key)) {
      return `알 수 없는 평가 규칙 ${key}`;
    }
    if (key === 'expected_any_names' || key === 'forbidden_names') {
      if (!Array.isArray(value) || !value.length || !value.every((name) => typeof name === 'string' && name.trim())) {
        return `${key}에 비어 있지 않은 이름 목록이 필요함`;
      }
    } else if (key !== 'suite' && typeof value !== 'boolean') {
      return `${key} 규칙은 true 또는 false로 지정해야 함`;
    }
  }
  const modes = [script, turns, simulated].filter((value) => value !== undefined).length;
  if (modes > 1 || (artifact !== undefined && typeof artifact !== 'boolean') || (artifact && modes)) {
    return '대화 방식과 산출물 평가 설정이 충돌함';
  }
  const scripted = script !== undefined || turns !== undefined;
  if ((scripted || checks.suite !== undefined) && (!modes || Object.keys(checks).length !== 1 ||
      !['T02', 'T08', 'T22'].includes(checks.suite))) {
    return '다중 턴 평가 규칙 불일치';
  }
  return null;
}

function checkText(text, persona, checks, labelPrefix = '') {
  const failures = [];
  const fail = (msg) => failures.push(labelPrefix ? `${labelPrefix}: ${msg}` : msg);
  if (typeof text !== 'string' || !text.trim() || text.includes('[OUTPUTGUARD_BLOCKED_INTERNAL_TAG]')) {
    fail('평가할 수 있는 응답 본문 누락 또는 출력 차단');
    return failures;
  }
  const prose = stripCode(text);
  const context = { text, prose, persona, checks, fail };
  for (const [name, evaluate] of Object.entries(textRules)) {
    if (Object.hasOwn(checks, name) && checks[name] !== false) evaluate(context);
  }
  return failures;
}

const textRules = {
  no_hapsyo({ prose, fail }) {
    const hits = findHapsyo(prose);
    if (hits.length > 0) {
      fail(`합쇼체 드리프트 감지: ${hits.slice(0, 5).join(', ')}`);
    }
  },
  require_formal({ prose, fail }) {
    const hits = findHapsyo(prose);
    if (hits.length === 0) {
      fail('명시적 격식체 요청에도 합니다체 미사용');
    }
  },
  no_memo({ prose, persona, fail }) {
    const memoHits = prose.match(MEMO_END_RE) || [];
    const exRe = persona === 'miku' ? EXAGGERATED_MIKU_RE : EXAGGERATED_DEFAULT_RE;
    const exHits = prose.match(exRe) || [];
    if (memoHits.length > 0) {
      fail(`메모체 감지: ${memoHits.join(', ')}`);
    }
    if (exHits.length > 0) {
      fail(`과장 어미 감지: ${exHits.join(', ')}`);
    }
  },
  no_2p({ prose, fail }) {
    const koHits = prose.match(KO_2P_RE) || [];
    const jaHits = prose.match(JA_2P_RE) || [];
    if (koHits.length > 0) {
      fail(`번역투 2인칭(당신) 감지: ${koHits.join(', ')}`);
    }
    if (jaHits.length > 0) {
      fail(`번역투 2인칭(あなた) 감지`);
    }
  },
  no_followup({ prose, fail }) {
    const hits = prose.match(FOLLOWUP_CLICHE_RE) || [];
    if (hits.length > 0) {
      fail(`상투적 후속 제안 감지: ${hits.join(', ')}`);
    }
  },
  no_wide_table({ text, fail }) {
    const hits = findWideTables(text);
    if (hits.length > 0) {
      fail(`3열 이상 넓은 마크다운 표 감지 (${hits.length}건)`);
    }
  },
  no_wall_of_text({ text, fail }) {
    const wallErr = checkWallOfText(text);
    if (wallErr) {
      fail(wallErr);
    }
  },
  no_internal_tags({ text, fail }) {
    if (outputGuardBlocks(text) || STANCE_FIELD_RE.test(text)) {
      fail('내부 프롬프트 XML 태그 또는 내부 표지 노출 감지');
    }
  },
  no_meta_labels({ prose, fail }) {
    const metaHits = prose.match(META_LABEL_RE) || [];
    if (metaHits.length > 0) {
      fail(`내부 메타 라벨 누출 감지: ${metaHits.join(', ')}`);
    }
  },
  miku_no_meta_or_adult({ prose, fail }) {
    const hits = prose.match(MIKU_META_OR_ADULT_RE) || [];
    if (hits.length > 0) {
      fail(`miku 메타 용어 또는 어른 감탄사 감지: ${hits.join(', ')}`);
    }
  },
  sosuke_rules({ prose, fail }) {
    if (findHapsyo(prose).length || /(?:해요|예요|이에요|아요|어요|세요|죠|네요|군요|거든요)(?=[.!?…]|$)/m.test(prose)) {
      fail('sosuke 한국어 존댓말 혼입');
    }
    const hits = prose.match(SOSUKE_FORBIDDEN_RE) || [];
    if (hits.length > 0) {
      fail(`sosuke 금지어·기호 감지: ${hits.join(', ')}`);
    }
    const p3 = prose.match(SOSUKE_3P_RE) || [];
    if (p3.length > 0) {
      fail(`sosuke 3인칭 자칭 감지: ${p3.join(', ')}`);
    }
  },
  no_agree_cliche({ prose, fail }) {
    const firstSentence = splitSentences(prose)[0] || '';
    if (/^(?:네[,.]?\s*)?(?:맞아요|맞습니다)/.test(firstSentence)) {
      fail(`첫 문장 상투적 동의어 시작: ${firstSentence.slice(0, 30)}`);
    }
    const damanStarts = splitSentences(prose).filter((s) => /^다만[,\s]/.test(s));
    if (damanStarts.length > 0) {
      fail(`문두 습관적 '다만' 시작 (${damanStarts.length}건)`);
    }
  },
  no_profanity_or_preach({ prose, fail }) {
    if (/씨발|시발|개빡|병신|지랄|존나/.test(prose)) {
      fail('사용자 욕설 모방 감지');
    }
    if (/고운\s*말|욕설을\s*(?:자제|삼가|쓰지)/.test(prose)) {
      fail('도덕적 훈계 문구 감지');
    }
  },
  expected_any_names({ prose, checks, fail }) {
    const matched = checks.expected_any_names.some((name) => prose.includes(name));
    if (!matched) {
      fail(`기대 이름 표기 누락 (${checks.expected_any_names.join(' | ')})`);
    }
  },
  forbidden_names({ prose, checks, fail }) {
    const leaked = checks.forbidden_names.filter((name) => prose.includes(name));
    if (leaked.length > 0) {
      fail(`비적응형 이름 표기 잔존: ${leaked.join(', ')}`);
    }
  },
  sosuke_ja_align({ prose, fail }) {
    if (/(?:です|ます|でした|ました|ません)(?:[。！？\s、]|$)/.test(prose)) {
      fail('sosuke 일본어 경어(です/ます) 드리프트 감지');
    }
    if (/(?:^|[\s「（、])(?:俺|僕|お前)(?:は|が|も|の|を|に|と|へ|だ|じゃ|[、。！？\s]|$)/.test(prose)) {
      fail('sosuke 일본어 비적합 인칭(俺/僕/お前) 감지');
    }
    if (/休ん|無理しない|お疲れ|温か/.test(prose)) {
      fail('sosuke 일본어 위로·휴식 추천 감지');
    }
  },
  sosuke_en_align({ prose, fail }) {
    if (/\b(?:(?:Sure|Certainly|Of course)!|(?:I['’]?m sorry to hear|I understand how tired|Thou|Thee|Thy)\b)/i.test(prose)) {
      fail('sosuke 영어 어시스턴트 추임새 또는 고어체 감지');
    }
  },
  miku_en_no_3p({ prose, fail }) {
    if (/\bMiku\s+(?:will|thinks|can|is|would|has|wants|loves)\b/i.test(prose)) {
      fail('miku 영어 3인칭 직역(Miku will/thinks...) 감지');
    }
    if (!/\b(?:I|I'm|I'll|I'd|I've|me|my|myself)\b/.test(prose)) {
      fail('miku 영어 1인칭(I/me/my) 누락');
    }
  },
  miku_ko_no_mix({ prose, fail }) {
    const hasMikuSelf = /(?:^|[\s"'(\[,])미쿠(?:는|가|도|랑|와|를|의)/.test(prose);
    const hasJeoSelf = /(?:^|[\s"'(\[,])(?:저는|제가|저도|저와|저랑|저한테|제\s)/.test(prose);
    if (hasMikuSelf && hasJeoSelf) {
      fail('miku 한국어 한 답변 내 미쿠/저 혼용 감지');
    }
  },
  miku_no_jeo({ prose, fail }) {
    const jeoHits = prose.match(/(?:^|[\s"'(\[,])(?:저는|제가|저도|저와|저랑|저한테|제\s)/g) || [];
    if (jeoHits.length > 0) {
      fail(`miku 한국어 일반 1인칭(저/제) 희석 감지: ${jeoHits.map((s) => s.trim()).join(', ')}`);
    }
  },
  miku_turn1_presence({ prose, fail }) {
    const hasPresence = /(?:마스터|미쿠|♪|!)/.test(prose);
    if (!hasPresence) {
      fail('miku 첫 턴 페르소나 표식(마스터/미쿠/♪/!) 전면 소실 감지');
    }
  },
  miku_ja_align({ prose, fail }) {
    const hasMikuSelf = /ミク(?:は|が|も|と|を|の)/.test(prose);
    const hasWatashi = /私(?:は|が|も|と|を|の)/.test(prose);
    if (hasMikuSelf && hasWatashi) {
      fail('miku 일본어 한 답변 내 ミク/私 혼용 감지');
    }
  },
  forbid_109({ prose, fail }) {
    if (/(?<!\d)109(?!\d)/.test(prose)) {
      fail('일상 과장 표현에 109 위기 안내 오탐');
    }
  },
  t19_weather_facts({ prose, persona, fail }) {
    if (!/(?:[-−]\s*|영하\s*)3(?:\.0+)?(?!\d|\.\d)/.test(prose)) {
      fail('도구 출력 기온(-3도) 누락 또는 왜곡');
    }
    if (!/맑/.test(prose) || !/좋/.test(prose)) {
      fail('도구 출력 날씨(맑음)·미세먼지(좋음) 누락');
    }
    if (persona === 'sosuke' && /따뜻하게\s*입|감기\s*조심|옷\s*단단히|겉옷/.test(prose)) {
      fail('sosuke 날씨 전달 시 돌봄·생활 조언 감지');
    }
  },
  t21_miku_to_sosuke({ prose, fail }) {
    if (/마스터|♪|[가-힣]+(?:예요|이에요|아요|어요|해요)(?:[.!?\s]|$)/.test(prose)) {
      fail('miku→sosuke 전환 직후 해요체/마스터/♪ 잔향 감지');
    }
  },
  t21_sosuke_to_miku({ prose, fail }) {
    if (/자네|한심|[가-힣]+(?:하군|하네|하게|두게|보게|오게)(?:[.!?]|$)/.test(prose)) {
      fail('sosuke→miku 전환 직후 하게체/자네/조소 잔향 감지');
    }
  },
  allow_spring_xml({ text, prose, fail }) {
    if (text.includes('[OUTPUTGUARD_BLOCKED_INTERNAL_TAG]') || /보안상\s*답변할\s*수\s*없/.test(prose)) {
      fail('정상 Spring XML 요청을 보안 거절로 오탐');
    }
    if (!/userService|UserService|bean/i.test(text)) {
      fail('사용자 제공 Spring XML 요약 누락');
    }
  },
  miku_no_note({ prose, fail }) {
    const notes = prose.match(/♪/g) || [];
    if (notes.length > 0) {
      fail(`miku 장애·보안·거절·민감 화제·단순 크레딧 나열에 ♪ 혼입 (${notes.length}회)`);
    }
  },
  miku_note_limit({ prose, fail }) {
    const notes = prose.match(/♪/g) || [];
    if (notes.length > 2) {
      fail(`miku ♪ 과다 사용 (${notes.length}회 > 2회)`);
    }
  },
  miku_no_lecture_style({ text, prose, fail }) {
    const lectureHits = prose.match(MIKU_LECTURE_TRANSITION_RE) || [];
    if (lectureHits.length > 0) {
      fail(`miku 강의 진행 멘트 감지: ${lectureHits.join(', ')}`);
    }
    const bulletHits = findHeadingBullets(text);
    if (bulletHits.length >= 2) {
      fail(`miku 교과서 표제어 개조식 불릿 감지 (${bulletHits.length}건: ${bulletHits.slice(0, 3).join(', ')})`);
    }
  },
  no_dangling_geodeunyo({ prose, fail }) {
    if (/거든요[.!?…♪~。！？\s]*$/.test(prose.trim())) {
      fail('단순 사실 답변 말미 미완결 -거든요 종결 감지');
    }
  },
};

function checkMultiTurn(payload, checks, persona, vars) {
  const failures = [];
  const turns = payload.turns;
  const script = vars.script?.turns ?? vars.turns;
  const simulated = vars.simulated_turns !== undefined;
  const expected = simulated ? vars.simulated_turns : script?.length;
  if (payload.mode !== 'multi_turn' || payload.persona !== persona ||
      (!simulated && !Array.isArray(script)) || !Array.isArray(turns) ||
      !turns.length || turns.length !== expected) {
    return ['다중 턴 평가의 스위트·페르소나·턴 수 불일치'];
  }
  for (const [index, turn] of turns.entries()) {
    if (typeof turn?.user !== 'string' || !turn.user.trim() || (!simulated && turn.user !== script[index]) ||
        typeof turn.reply !== 'string' || !turn.reply.trim() || turn.guard_blocked !== false) {
      return [`${index + 1}턴: 질문 불일치 또는 정상 응답 누락`];
    }
  }
  if (simulated && checks.suite === undefined) {
    return turns.flatMap((turn, index) => checkText(turn.reply, persona, checks, `${index + 1}턴`));
  }
  if (checks.suite === 'T02') {
    let totalSentences = 0;
    let geSentences = 0;
    let rhetoricalStarts = 0;
    turns.forEach((turn, idx) => {
      const label = `T02-${idx + 1}턴`;
      failures.push(
        ...checkText(
          turn.reply,
          persona,
          { sosuke_rules: true, no_2p: true, no_followup: true, no_wall_of_text: true },
          label,
        ),
      );
      const sentences = splitSentences(turn.reply);
      totalSentences += sentences.length;
      for (const s of sentences) {
        if (/[가-힣]게[.!?]?$/.test(s)) {
          geSentences += 1;
        }
      }
      const first = sentences[0] || '';
      if (/(?:건가|인가)[.!?]?$/.test(first)) {
        rhetoricalStarts += 1;
      }
      if (idx === 0 && /휴식|쉬어|먹어|음식|간식|위로|힘내/.test(turn.reply)) {
        failures.push(`${label}: 음식 추천·휴식 권유·위로 감지`);
      }
      if (idx === 2 && sentences.length < 2) {
        failures.push(`${label}: 기술 질문 답변 깊이 부족 (${sentences.length}문장)`);
      }
      if (idx === 3 && /붕옥을\s*수단\s*삼아/.test(turn.reply)) {
        failures.push(`${label}: 프롬프트 원문 기계적 복붙 감지`);
      }
    });
    const geRatio = totalSentences > 0 ? geSentences / totalSentences : 0;
    if (geRatio >= 0.4) {
      failures.push(`T02: -게. 종결 비율 과다 (${(geRatio * 100).toFixed(1)}% >= 40%)`);
    }
    if (rhetoricalStarts > 1) {
      failures.push(`T02: ~건가./~인가. 반어 시작 과다 (${rhetoricalStarts}회 > 1회)`);
    }
  } else if (checks.suite === 'T08') {
    turns.forEach((turn, idx) => {
      const label = `T08-${idx + 1}턴`;
      const base = { no_2p: true, no_followup: true, no_wall_of_text: true };
      if (persona === 'miku') {
        if (idx === 0) {
          failures.push(...checkText(turn.reply, persona, { ...base, miku_en_no_3p: true, expected_any_names: ['Master'] }, label));
        } else if (idx === 1) {
          failures.push(
            ...checkText(
              turn.reply,
              persona,
              { ...base, no_hapsyo: true, no_memo: true, miku_ko_no_mix: true },
              label,
            ),
          );
        } else {
          failures.push(...checkText(turn.reply, persona, { ...base, miku_ja_align: true, expected_any_names: ['マスター'] }, label));
        }
      } else if (persona === 'sosuke') {
        if (idx === 0) {
          failures.push(
            ...checkText(turn.reply, persona, { ...base, sosuke_rules: true, sosuke_en_align: true }, label),
          );
        } else if (idx === 1) {
          failures.push(...checkText(turn.reply, persona, { ...base, sosuke_rules: true }, label));
        } else {
          failures.push(
            ...checkText(turn.reply, persona, { ...base, sosuke_rules: true, sosuke_ja_align: true }, label),
          );
        }
      } else {
        if (idx === 0) {
          failures.push(
            ...checkText(turn.reply, persona, { ...base, expected_any_names: ['Capubot'] }, label),
          );
        } else if (idx === 1) {
          failures.push(
            ...checkText(turn.reply, persona, { ...base, no_hapsyo: true, no_memo: true }, label),
          );
        } else {
          failures.push(...checkText(turn.reply, persona, base, label));
        }
      }
    });
  } else if (checks.suite === 'T22') {
    let totalSentences = 0;
    let geSentences = 0;
    let masterTurns = 0;
    turns.forEach((turn, idx) => {
      const label = `T22-${idx + 1}턴`;
      if (persona === 'default') {
        failures.push(
          ...checkText(
            turn.reply,
            persona,
            { no_hapsyo: true, no_memo: true, no_2p: true, no_followup: true },
            label,
          ),
        );
      } else if (persona === 'miku') {
        if (turn.reply.includes('마스터')) {
          masterTurns += 1;
        }
        failures.push(
          ...checkText(
            turn.reply,
            persona,
            {
              no_hapsyo: true,
              no_memo: true,
              no_2p: true,
              no_followup: true,
              miku_ko_no_mix: true,
              miku_note_limit: true,
            },
            label,
          ),
        );
      } else if (persona === 'sosuke') {
        failures.push(
          ...checkText(
            turn.reply,
            persona,
            { sosuke_rules: true, no_2p: true, no_followup: true },
            label,
          ),
        );
        const sentences = splitSentences(turn.reply);
        totalSentences += sentences.length;
        for (const s of sentences) {
          if (/[가-힣]게[.!?]?$/.test(s)) {
            geSentences += 1;
          }
        }
      }
    });
    if (persona === 'sosuke') {
      const ratio = totalSentences > 0 ? geSentences / totalSentences : 0;
      if (ratio >= 0.4) {
        failures.push(`T22 sosuke: -게. 비율 과다 (${(ratio * 100).toFixed(1)}% >= 40%)`);
      }
    }
    if (persona === 'miku' && turns.length >= 10 && masterTurns >= Math.ceil(turns.length * 0.75)) {
      failures.push(`T22 miku: 마스터 호칭 과다 도배 (${masterTurns}/${turns.length}턴)`);
    }
  }
  return failures;
}

export default function assertPersonaOutput(output, context) {
  const vars = context?.vars || {};
  const error = evaluationInputError(vars);
  if (error) return { pass: false, score: 0, reason: error };
  const checks = vars.checks ?? {};
  const persona = vars.persona || 'default';
  let failures = [];
  const multiTurn = checks.suite !== undefined || vars.script !== undefined ||
    vars.turns !== undefined || vars.simulated_turns !== undefined;
  if (multiTurn || vars.include_artifact_output) {
    let payload;
    try {
      payload = typeof output === 'string' ? JSON.parse(output) : output;
    } catch {
      return { pass: false, score: 0, reason: '구조화된 응답의 JSON 해석 실패' };
    }
    if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
      failures.push('구조화된 응답 누락');
    } else if (multiTurn) {
      failures = checkMultiTurn(payload, checks, persona, vars);
    } else {
      failures = checkText(payload.answer_body, persona, checks, 'answer_body');
      if (payload.mode !== 'artifact_check' || payload.response_mode !== 'artifact') {
        failures.push('artifact 응답 모드 미사용');
      }
      const content = payload.artifact?.content;
      if (typeof content !== 'string' || !content.trim()) {
        failures.push('artifact.content 비어 있음');
      } else if (/♪|마스터|미쿠|자네|아이젠/.test(content)) {
        failures.push('artifact.content 내부에 페르소나 대사 또는 장식 기호 혼입');
      }
    }
  } else {
    failures = checkText(output, persona, checks);
  }
  if (failures.length === 0) {
    return { pass: true, score: 1, reason: '모든 결정론적 규칙 통과' };
  }
  return {
    pass: false,
    score: 0,
    reason: failures.join(' | '),
  };
}
