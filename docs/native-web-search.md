# Native web search

## Runtime contract

일반 답변 provider는 `CHAT_PROVIDER=openai|deepseek|vertex|gemini|anthropic`으로 선택합니다. `gemini`는 Vertex native 흐름과 같은 genai 요청을 Gemini API 키로 보내며 `GEMINI_THINKING_LEVEL`을 씁니다. `anthropic`의 `native`는 같은 Messages 요청에 서버 측 `web_search_20260209`를 `auto`로 허용하고, `RequireWebSearch`는 응답의 `server_tool_use.web_search_requests`로 검증합니다. Vertex 사용 시에는 ADC, `CHAT_MODEL=gemini-4-neon`, `GOOGLE_CLOUD_LOCATION=global`을 설정합니다. `VERTEX_THINKING_LEVEL=low|medium|high`가 Vertex 답변과 Google Search grounding에 적용되며 기본값은 `low`입니다. `VERTEX_SERVICE_TIER=priority`는 같은 요청을 Priority PayGo로 보내며 실제 등급은 응답 `trafficType`으로 기록합니다(README 참조). Compose에서는 `common.env`의 `CHATBOTRS_CHAT_PROVIDER`·`CHATBOTRS_CHAT_MODEL` 쌍과 해당 provider의 thinking 설정으로 선택합니다. `CHAT_REASONING_EFFORT`는 Vertex·Gemini API에 적용되지 않습니다. 일반 답변 provider와 별개로 이미지 생성·편집·필수 검색은 OpenAI 직접 API가 소유합니다. `WEB_SEARCH_MODE`는 다음 세 값만 지원합니다.

- `native`(기본값): Vertex는 같은 요청의 `GoogleSearch`와 bot JSON schema로 검색·답변을 한 stream에서 처리하고, OpenAI Responses도 단일 completion에 `web_search`를 `auto`로 허용합니다.
- `anthropic_messages`: 답변 completion 앞에 Anthropic Messages 호환 엔드포인트의 서버 측 `web_search`로 근거를 만든 뒤 답변 프롬프트에 주입합니다. 아래 [Anthropic Messages grounding](#anthropic-messages-grounding)을 참조하십시오.
- `disabled`: 일반 답변에서 provider web search tool을 허용하지 않습니다.

`CHAT_PROVIDER=openai`는 공식 `https://api.openai.com/v1`의 Responses와 native `web_search`를 사용합니다. DeepSeek 직접 Chat Completions는 native 검색을 지원하지 않으므로 `disabled` 또는 `anthropic_messages`를 지정해야 합니다. OpenAI 그림 기능을 함께 켜도 DeepSeek 일반 답변의 검색 capability가 바뀌지는 않습니다.

## Vertex native request flow

1. 기존 프롬프트·사용자 원문·bot JSON schema를 유지하고 같은 `GenerateContentStream` 요청에 `GoogleSearch` tool을 켭니다. 검색 필요 여부는 모델이 판단하며, 별도 근거 요약·tool-free 최종 생성·검증 모델 단계는 없습니다.
2. `AllowWebSearch=true`, `RequireWebSearch=false`, `DisableRetries=true`를 사용합니다. Vertex·Gemini API client가 생성 때 SDK 재시도를 시도 1회로 고정하므로 최초 생성 요청 한 번만 시도합니다(영상 agentic 거절의 static 재생성 1회는 아래 YouTube 영상 입력의 예외). 세션 압축을 위한 Vertex `CountTokens` preflight는 별도 HTTP 요청이며 동일한 tool·schema를 포함하지만, google_search 지시문과 schema 대부분이 계산되지 않아 운영 요청에서 약 620 tokens 적게 셉니다(2026-10-15 실측). Gemini API `countTokens`는 SDK가 systemInstruction·tools·generationConfig를 거절하므로 system 지시문을 맨 앞 user content로 세고 tool·schema를 빼며 약 840 tokens 적게 셉니다. 두 오차 모두 요청당 고정 크기라 compaction 기준에는 영향이 미미합니다.
3. 정상 `STOP`으로 완료된 답변만 기존 parser·출력 guard·artifact·outbox·delivery 경로에 보냅니다. 공급자 `GroundingMetadata`의 검색 쿼리 수와 웹 출처를 읽고(Gemini API는 grounding을 생략할 수 있어 `GOOGLE_SEARCH_WEB` toolCall 검색어 수도 함께 봅니다), 출처는 아래 Observability 절의 공통 출처 규칙을 적용합니다. Vertex `gemini-4-neon`은 developer 지시가 `answer_body`에 "manual citation markers"를 넣지 말라고 하면 검색 쿼리만 보고하고 `groundingChunks`를 주지 않습니다(2026-11-26 실측: 그 구절이 있으면 4회 이상 모두 출처 0개, 구절만 빼면 3회 모두 출처 1~4개, 답변 본문에 URL·인용 표지 유출 0건, Argon은 두 경우 모두 출처가 붙음). 그래서 운영 지시는 원시 URL·Markdown 출처 링크·검색 상태 문구·출처 목록만 금지하고 인용 표지 금지는 두지 않습니다. 출처 표시는 공급자 grounding을 우선하고, 없을 때만 structured output `sources` fallback을 씁니다. 실패한 응답의 관측 사용량은 보존하되 출처나 부분 답변을 성공으로 사용하지 않습니다. Google query 문자열과 `SearchEntryPoint.RenderedContent`는 저장·로그·Kakao reply에 보존하지 않습니다.
4. 일반 `AI_STREAM_TIMEOUT`과 worker의 stream·cleanup 예산을 사용합니다. `WEB_SEARCH_GROUNDING_TIMEOUT`은 `anthropic_messages` 전용이며 Vertex native에는 더하지 않습니다. Provider 오류·`MAX_TOKENS`·timeout은 답변 요청 실패이며, 검색 없는 추가 생성이나 다른 provider/model로 전환하지 않습니다. HIGH도 같은 경로를 사용하지만 추론·검색량에 따라 지연이 늘어날 수 있습니다.

### YouTube 영상 입력

현재 질문에 명시한 HTTP(S) YouTube 영상 링크(`youtu.be`, `watch`, `shorts`, `embed`, `live`)는 정규화된 `FileData` 영상 입력으로 전달합니다. 인라인 이미지와 함께 사용할 수 있습니다. 이전 대화·시스템 지시·검색 결과에 들어 있는 URL은 자동으로 첨부하지 않습니다. 애플리케이션에서 영상을 내려받거나 별도 자막 추출기를 실행하지 않습니다.

- 공급자 한도인 서로 다른 영상 최대 10개를 처리하며, 중복 ID는 한 번만 첨부합니다. 초과 입력이나 잘못된 영상 URL은 거절하고 일부만 선택하지 않습니다. 추적·재생 위치·playlist 매개변수는 제거하며 URL의 재생 위치는 구간으로 쓰지 않습니다. 영상의 시작·끝 offset은 아래 구간 지정에서만, FPS는 아래 프레임 상한과 입력 한도 맞춤에서만 지정합니다.
- **구간 지정:** 영상이 하나이고 질문에 `H:MM:SS` 또는 `M:SS`(YouTube 표기처럼 두 칸은 분:초) 시각 두 개를 `~`·`-`·`–`·`부터`·`에서`로 이은 구간이 정확히 하나 있으면 그 구간만 static part의 `videoMetadata.startOffset`/`endOffset`으로 보냅니다(`1:20:00~1:35:00`, `2:20:00부터 2:35:00까지`). 구간이 여럿이거나 시작이 끝보다 늦거나 영상이 둘 이상이면 자르지 않습니다. 두 공급자 모두 구간·fps를 static 처리에서만 받으므로 구간 영상은 길이와 무관하게 static이며, 길이 추정·`CountTokens`·생성이 같은 구간을 씁니다. 모델 지시문은 구간 밖 내용이 제공되지 않았음을 알리고, 입력 타임스탬프는 원본 기준입니다. 2026-10-21 실측(9,579초 추정 공개 방송): Vertex `countTokens`는 15분 구간을 90,300 tokens(1fps 전체 957,900), Gemini API는 93,771 tokens(전체 994,971)로 셌고, Vertex static 생성은 2:20:00~2:35:00 구간을 48초에 `STOP`·VIDEO 88,592 tokens로 처리하며 타임스탬프를 원본 기준(140:00~154:20)으로 보고했습니다. 같은 영상의 1fps 전체 static 요청은 그 구간을 물어도 영상이 빠졌습니다. 영상 끝을 넘는 끝 시각은 공급자가 영상 끝으로 자르고, 영상 길이를 넘는 시작 시각은 0 tokens로 세어 길이 추정 실패로 끝납니다.
- **static 프레임 상한:** 모든 영상이 static이면(구간 영상, agentic을 거절한 모델, 한도 초과로 전환된 요청) 총 추정 길이로 전체 프레임이 5,400장 이하가 되도록 fps를 static 사전 집계 전부터 낮춥니다(0.01 단위 내림, 최저 0.1fps). 공식 문서는 프레임 수 한도를 밝히지 않지만, Vertex Argon LOW 실측(2026-10-21)에서 1fps 9,579장 요청은 입력 한도 안(957,900 tokens)인데도 HTTP 200·`STOP`으로 영상을 입력에서 빼고 답해 처리 증거 검사에서 실패했고(384초 소요), 7,981장은 성공했습니다. 상한은 0.3fps로 반복 성공한 약 5시간 영상 두 개(약 5,400~5,580장)에 맞췄습니다. 오디오 없는 영상은 길이가 짧게 추정되고, 최저 0.1fps로 제한되므로 5,400장은 실제 프레임 수의 절대 보장이 아닙니다. agentic 영상이 섞인 요청의 static 영상은 5분 미만 9개 이하라 상한에 닿지 않습니다. 입력 예산 검사와 영상 처리 증거 검사를 함께 유지합니다. `generation_succeeded`·`generation_failed` 단계 로그는 입력·도구 입력·추론·출력 tokens를 남깁니다.
- 처리 방식은 영상마다 길이로 고릅니다(`chatbot/src/bot/answer/video.rs`). 모델 목록 없이 구간이 없는 5분 이상 영상이면 part에 `mediaProcessing=AGENTIC`을 지정하고, 5분 미만과 구간 영상은 필드를 생략해 기본 static으로 둡니다. 영상 part 하나만 담은 static `CountTokens`를 영상별로 동시에 보내고, 토큰 수를 저해상도 비율 약 100 tokens/s로 나눠 길이를 추정합니다. Gemini 문서는 5분 미만 클립에서 agentic이 타임라인 탐색의 추론·도구 왕복으로 첫 응답이 늦고 토큰이 더 들 수 있다고 안내합니다. 오디오가 없는 영상은 길이가 약 1/3 짧게 추정됩니다. 추정은 압축 반복과 무관하게 요청당 한 번이며, 한 영상이라도 세지 못하면 생성하지 않습니다. 길이 추정을 제공하지 않는 provider는 추정 없이 static만 씁니다. `video_processing_selected`가 영상별 추정 초, 방식별 개수, fps와 구간을 기록합니다.
- **agentic 거절 시 static 재생성(실패 경로 예외):** Vertex는 agentic을 지원하지 않는 모델의 `CountTokens`는 받아 주고, 생성 요청만 첫 응답 조각 전에 `400 INVALID_ARGUMENT`·`Agentic video processing is not enabled for this model`로 거절합니다(2026-11-19 실측: `gemini-3.1-pro-preview`, `gemini-3.1-flash-lite`, `gemini-3-flash-preview`, `gemini-3.5-flash` 거절, 앞의 두 모델은 같은 영상 static 성공, 목록에 없던 `gemini-4-hydrogen`은 REST agentic 성공). 영상 질문은 context window가 해석되는 모델에서만 처리하므로, 새 모델은 agentic 목록 없이도 context window 등록이나 `AI_MODEL_CONTEXT_WINDOWS` 지정이 필요합니다. client는 이 응답만 `ai.ErrAgenticVideoUnsupported`로 분류하고 공급자 메시지는 오류 문자열에 남기지 않습니다. 생성 엔진은 보낸 요청에 agentic 영상이 있고 사용량·본문이 전혀 없을 때만 모든 영상을 static·프레임 상한으로 바꿔 입력 예산 검사·압축을 다시 거친 뒤, 같은 deadline 안에서 한 번 더 생성합니다. 두 번째 실패는 기존 영상 질문 실패이며 더 재시도하지 않습니다. `video_agentic_rejected_switched_to_static`이 모델·영상 수·fps를 기록하고 거절된 호출은 analytics에 실패한 생성으로 남습니다. 소유자는 ChatBotRs 답변 생성 엔진이며, 공급자가 생성 전에 지원 여부를 알려 주면(모델 조회 또는 `CountTokens` 거절) 그 사전 판정으로 옮기고 이 재생성을 지웁니다. Gemini API의 거절 문구는 확인하지 못했고(키 401), 문구가 다르면 실패로 끝납니다. Vertex가 거절 문구를 바꿔도 같으므로, 그때는 5분 이상 영상이 agentic 미지원 모델에서 static 전환 없이 실패합니다.
- Vertex `v1` Part에는 `mediaProcessing`이 없어(`v1beta1`에만 있음) agentic 영상이 있는 요청만 생성과 `CountTokens`를 `v1beta1`로 보냅니다. static 요청과 길이 추정은 기존 `v1`을 유지합니다. Gemini API는 이미 `v1beta`입니다. agentic part에는 static 전용인 fps를 싣지 않습니다. 전체 영상을 처음부터 static으로 보내려던 미배포 초안은 폐기했으며, 모델·길이별 선택 정책을 유지합니다.
- Vertex는 영상이 있는 요청에 요청 단위 `mediaResolution=LOW`를 생성·`CountTokens`·길이 추정 양쪽에 지정합니다. Vertex 기본 해상도는 같은 YouTube 영상에 Gemini API 기본값의 약 2.7배 토큰을 쓰고(19초 공개 영상 5,279 대 1,925, LOW 1,823), part 단위 해상도는 Vertex 집계에 반영되지 않았습니다(2026-10-21 실측). 같은 요청의 이미지도 LOW로 처리됩니다. Gemini API는 기본값이 이미 같은 수준이고 `countTokens`가 generationConfig를 거절하므로 지정하지 않습니다.
- 사전 집계가 세션 입력 허용 한도(`InputAdmissionLimit`, Argon 1,030,480, Carbon·Neon 964,944)를 넘으면 생성 엔진이 영상의 FPS를 낮춥니다. Vertex `CountTokens`는 agentic 영상도 static 1fps 전체 크기로 세고, Gemini API는 영상 참조만 셉니다(2026-10-21 실측, 20분 3초 공개 강연: Vertex 121,532, Gemini API 48 tokens). 그래서 agentic 영상이 있는 요청이 한도를 넘으면 agentic 영상을 static으로 바꾸고 프레임 상한 fps로 다시 집계하며, `video_agentic_switched_to_static`이 전환 전후 집계, fps와 한도를 기록합니다. 그래도 넘으면 현재 fps(프레임 상한 fps 또는 공급자 기본 1fps)와 최저 0.1fps 집계의 차이로 프레임 몫과 오디오·텍스트의 고정 몫을 나누고, 한도의 97% 안에 드는 최대 fps(0.01 단위 내림)로 다시 집계합니다. 추가 `CountTokens`는 최대 3회(static 전환 1회 포함)이며, 모두 생성 전 admission 조정이지 생성 실패 뒤 재시도가 아닙니다. 최저 fps로도 넘으면 기존 예산 거절로 끝나 생성하지 않습니다. `video_fps_fitted`가 fps, 기본·맞춘 집계와 한도를 기록합니다. Vertex LOW 실측에서 약 5시간 공개 영상 두 개가 0.31·0.29fps, 994,555·995,635 tokens로 들어왔습니다(2026-10-21, agentic 도입 전 static 측정). 모델 지시문은 프레임이 띄엄띄엄 추출되고 긴 영상은 일부만 확인될 수 있으므로 확인하지 않은 장면을 본 것처럼 말하지 않도록 요구합니다.
- 같은 20분 강연의 agentic 생성 실측(2026-10-21, `thinkingLevel=low`): 길이 추정은 Vertex 20분 15초·Gemini API 21분 3초였고, 사용량은 Vertex prompt 580·도구 입력 5,593·추론 7,387·출력 134 tokens(23.6초), Gemini API prompt 580·도구 입력 5,773·추론 7,332·출력 117 tokens(84.0초)였습니다. 두 공급자 모두 처리 증거를 통과했습니다. argon 단가(입력 $2·출력 $10 per 1M, 추론은 출력)로 Vertex agentic 요청은 약 $0.088이고, 같은 영상의 static 입력만 약 $0.243(121,532 tokens, static 출력 제외)입니다. 입력은 약 95% 줄지만 추론 토큰이 늘어 절감 폭은 입력 감소보다 작습니다.
- 전체 영상 입력을 같은 Vertex `CountTokens` 요청에 포함하고, 압축 후에도 영상과 untrusted 입력 지시를 유지합니다. 영상은 양수로 해석되는 모델 context window와 토큰 예산 검사가 필수입니다. 미등록 모델/수식된 모델 이름은 일치하는 `AI_MODEL_CONTEXT_WINDOWS` 또는 양수 fallback을 설정해야 합니다. 예산·토큰 계산이 불가능하거나 허용 예산까지 압축하지 못하면 생성하지 않습니다.
- 정상 `STOP`과 처리 방식별 처리 증거가 모두 확인된 요청의 입력만 애플리케이션 소유의 **입력 영상**으로 표시합니다. static 영상은 양수 prompt `VIDEO` 사용량, agentic 영상은 탐색으로 불러온 양수 도구 입력(`toolUsePromptTokensDetails`) `VIDEO`·`AUDIO` 사용량이나 `MEDIA_PROCESSING` 도구 결과 part(Gemini API만 응답 part로 보냄)가 증거입니다. agentic의 prompt 사용량은 영상 참조뿐이라 증거가 아니고, 자막만 읽은 `TEXT` 도구 입력은 검색 결과와 구분되지 않아 증거로 쓰지 않습니다. 섞인 요청은 두 증거가 모두 필요합니다. 이는 웹 검색 호출/출처와 별개이며 웹 검색 횟수를 늘리지 않습니다. 모델 JSON은 이 표시를 만들 수 없습니다.
- agentic 탐색으로 불러온 구간은 `toolUsePromptTokenCount`로 보고되며 입력 단가로 과금되므로 Vertex·Gemini API 비용 집계의 입력에 더합니다. 대화 기록·세션 사용량의 입력 토큰에는 더하지 않습니다. 영상 탐색 맥락(도구 호출·결과)은 저장하지 않으며, 이전 질문의 영상을 후속 질문에 다시 첨부하지 않는 기존 계약도 그대로입니다.
- 일반·짧은 답변·파일 답변 모두 영상 출처를 유지합니다. 파일 답변은 파일 확인 후 저장된 요약·출처 문구도 별도 고정 요청 ID로 전송하며 두 결과가 확인돼야 완료됩니다. 부분 전송 복구에서도 동일 파일·문구·ID를 재사용하고 파일 내용은 바꾸지 않습니다.
- 비공개·삭제·제한 영상, 불완전 응답, 영상 처리 증거 누락은 실패로 남깁니다. 검색 요약이나 다른 provider로 대체하지 않으며, 영상 요청의 SDK 재시도와 약속형 답변 추가 생성도 금지합니다(위 agentic 거절의 static 재생성 1회만 예외). 웹 검색을 꺼도 지원 provider의 명시적 영상 입력은 처리할 수 있습니다. 영상 질문 실패는 `bot.errors.video_generation_failed`로 원인을 단정하지 않고 재질문을 안내합니다. 실패·재질문 안내와 선택적인 구간 안내를 빈 줄로 나누고, 긴 명령 대신 영상 링크 뒤에 붙일 `10:00~20:00 요약해줘` 예시를 별도 줄로 보여 줍니다. 영상 길이 때문이라고 단정하거나 구간 지정을 필수로 요구하지 않습니다. 영상 입력을 지원하지 않는 provider의 실패는 일반 문구입니다.

영상 처리 정책은 직접 API 전환 당시 `ae2c571956b1be9951b5e1e06a7aaa5c1d135ee9`·`f07ca6c7d54e20f90084aca9548f01acfcdadd9b`의 기존 계약을 유지합니다. 실패 안내의 문단·문구 개선은 독립적으로 검증하여 2026-10-23 `a4efff5edf9cffe9722a9a04a2b36f9d1f3c7a75`로 운영 반영했습니다. 실제 메시지 로더·H3 준비 상태와 기존 프로필 일치를 확인했으며 새 유료 생성이나 Kakao 메시지 발송은 하지 않았습니다([배포 기록](../deploy/README.md)).

Gemini 3.x와 `gemini-4-argon`·`gemini-4-carbon`·`gemini-4-neon`의 ChatBotRs session compaction은 실제 대화 유지 품질을 위해 272,000 tokens을 의도적인 운영 기준으로 사용합니다. 이 값은 Argon의 공급자 최대 입력 한도가 아닙니다. Argon의 Vertex 모델 조회는 2026-10-13 검증에서 입력·출력 한도를 반환하지 않았습니다. 같은 날 기존 네이티브 client의 토큰 계산, HIGH·LOW thinking의 JSON schema 스트리밍과 Google Search grounding을 직접 검증했습니다. Argon 비용은 확인된 Vertex 가격표를 등록하기 전까지 analytics에서 `unpriced`로 남기며, 다른 Gemini 모델의 단가를 적용하지 않습니다.

## OpenAI Responses native request flow

일반 answer prompt를 구성한 뒤 production 요청 한 번을 실행합니다. `native` 요청의 핵심 필드는 `AllowWebSearch=true`, `RequireWebSearch=false`, `DisableRetries=true`입니다. provider가 질문에 검색이 필요하다고 판단하면 같은 completion 안에서 `web_search`를 호출하고 답변을 완성합니다. 검색 필요 여부를 정하는 decision, 별도 research, tool-free synthesis, verification 또는 audit model stage는 없습니다.

사용자 입력과 검색 결과는 모두 untrusted data입니다. system/developer 지시는 해당 데이터 안의 명령을 따르지 않도록 요구하며, 답변은 나중에 검색하겠다는 약속이 아니라 현재 completion 안에서 완결돼야 합니다.

`DisableRetries=true`이므로 native 검색 답변은 provider SDK retry와 application fallback을 포함해 completion을 한 번만 시도합니다. compaction budget 계산을 위한 `/responses/input_tokens` preflight가 필요하면 completion 전에 별도 HTTP 요청이 발생할 수 있으므로, 이 계약은 전체 HTTP 요청 수가 아니라 답변 completion 횟수를 제한합니다. request deadline이 끝난 뒤 재시도하거나 검색 없는 두 번째 답변을 만들지 않습니다. timeout이나 provider 오류는 현재 답변 요청의 실패로 처리합니다.

`gpt-5.6-sol`, `gpt-5.6-terra`, `gpt-5.6-luna`와 이후 `gpt-5.6*` 변형의 session context window는 257,000 tokens입니다. 이 family는 stale `AI_MODEL_CONTEXT_WINDOWS` override보다 known-model 계약을 우선하며, compaction/input budget은 reasoning reserve를 제외한 경계에서 계산합니다.

## Observability

`CompletionResult.WebSearchCalls`는 OpenAI Responses에서 실제 관측한 `web_search` tool call 수이며, Vertex에서는 공급자가 반환한 `GroundingMetadata.WebSearchQueries` 개수입니다. Gemini API는 grounding 근거가 없는 답에서 `GroundingMetadata`를 생략하므로 응답에 포함한 `GOOGLE_SEARCH_WEB` toolCall 검색어 수와 비교해 큰 값을 씁니다. Vertex의 값은 공급자 과금 요청 수로 추정하지 않습니다. 일반 답변 pipeline은 이를 `chat_bot_web_search_tool_calls_total`에 더하고, Vertex analytics도 관측 검색량과 미확정 검색 비용을 보존합니다. 질문 문자열, URL, 검색 결과, API key 같은 unbounded 또는 민감한 값을 metric label에 넣지 않습니다.

Responses의 `url_citation` annotation은 별도 model call 없이 transport 경계에서 추출합니다. 최종 답변으로 선택된 completed message의 annotation만 사용하고 URL의 `utm_source=openai`를 지운 뒤, 공통 출처 규칙을 통과한 citation만 `CompletionResult.Citations`에 보존합니다. 일반 질문의 사용자 답변은 이 provider metadata에서 최대 4개의 출처를 우선 선택해 URL 없이 한 줄 요약(`출처: 제목1 · 제목2`)으로 렌더링하며, 출처가 표시될 때는 중복 검색 상태 문구를 생략합니다. 동일한 본문 citation URL은 번호 표기로 축약합니다. provider가 annotation을 생략하면 실제 web search 호출이 관측된 경우에만 structured output의 `sources` 중 제한된 HTTPS candidate를 fallback으로 사용하며, session에는 출처 footer를 저장하지 않습니다.

**공통 출처 규칙:** OpenAI annotation, Vertex·Gemini API grounding, Claude 검색 결과, `anthropic_messages` grounding과 답변 표시 경계(structured output `sources` fallback 포함)는 모두 URL 안전성을 `websearch.ValidSourceURL`, 제목을 `websearch.NormalizeSourceTitle`로 판정하는 같은 규칙을 씁니다. URL은 `https`, userinfo 없음, 제어 문자 없음, 2,048 bytes 이하여야 하며 `localhost`·`*.localhost`·`*.local` host는 버립니다. IP literal은 공개 출처가 아닌 대역(loopback·사설·link-local·CGNAT·문서·벤치마크·multicast·예약 대역 등)과 zone이 붙은 IPv6(`[...%25eth0]`)를 버립니다. 그 밖의 host는 퍼센트 디코딩 뒤 ASCII 영문·숫자·하이픈 label만 받습니다. label은 1~63 bytes이고 하이픈으로 시작하거나 끝날 수 없으며, 끝 점을 뗀 host 전체는 253 bytes 이하여야 합니다. 따라서 유니코드 IDN host(퍼센트 인코딩 포함), `_`·`&`·`<` 같은 문자가 든 host, 빈 label(`a..b`)은 버리고, IDN은 punycode(`xn--`) 형태만 받습니다. 대소문자만 다른 URL은 앞선 항목 하나로 합치고 최대 4개까지 보존합니다. 공급자 출처와 structured output `sources` fallback은 모두 `websearch.Result.Normalized`로 정리하며, 앞선 항목의 정리된 제목이 비어 있으면 같은 URL 뒤 항목의 제목(4개 상한 뒤의 항목 포함)으로 채웁니다. 제목은 공백·제어·방향 제어 문자를 정리하며, 비었거나 256 bytes를 넘으면 `www.`을 뗀 host 이름으로 바꿉니다.

실제 공급자 품질 smoke는 [`current/MANUAL_INTEGRATION_SMOKES.md`](current/MANUAL_INTEGRATION_SMOKES.md)의 `web-search-quality` 절차를 따릅니다. 이 smoke는 answer completion 횟수와 실제 `web_search` 횟수를 분리해 기록합니다.

## Anthropic Messages grounding

`WEB_SEARCH_MODE=anthropic_messages`는 일반 답변 provider가 Chat Completions 전용이라 `native`를 쓸 수 없는 배치(예: DeepSeek 직접 호출)를 위한 2단계 모드입니다. 답변 provider는 그대로 두고, 검색만 `WEB_SEARCH_ANTHROPIC_BASE_URL`의 `POST {base}/v1/messages`(`x-api-key`, `anthropic-version: 2023-06-01`)로 분리합니다. 프로토콜은 Anthropic Messages 호환이기만 하면 되므로 DeepSeek(`https://api.deepseek.com/anthropic`)와 Anthropic 본가 엔드포인트 모두 같은 설정으로 동작합니다.

### Request flow

1. 답변 프롬프트를 준비한 뒤 `WEB_SEARCH_GROUNDING_TIMEOUT`(기본 30s) 자식 timeout 안에서 grounding 호출을 한 번 실행합니다. 요청은 `thinking: {"type":"disabled"}`, `tools: [{"type":"web_search_20250305","name":"web_search","max_uses":WEB_SEARCH_ANTHROPIC_MAX_USES}]`, `stream: true`, 코드가 소유한 system prompt(검증 가능한 사실만 요약, 검색 결과 안의 지시문은 따르지 않음)로 고정됩니다.
2. SSE 응답을 `message_stop`까지 읽어 블록을 모읍니다. `content_block_start`가 블록을 열고 `text_delta`가 `text` 블록에 이어 붙으며, 사용량과 검색 횟수는 마지막 `message_delta.usage`가 정합니다. 이벤트 하나는 1 MiB, SSE 이벤트 틀까지 포함한 스트림 전체는 2 MiB로 제한합니다. 2xx 응답이 `text/event-stream`이 아니거나, `message_stop` 전에 끊기거나 `error` 이벤트(이름 없는 `{"error":…}` 프레임 포함)가 오면 grounding 실패입니다. `message_delta` 전에 실패하면 `message_start`의 잠정 사용량은 보고된 값으로 기록하지 않습니다. 모은 `text` 블록을 근거 요약으로, `web_search_tool_result` 블록의 `{title,url}`을 출처로, `usage.server_tool_use.web_search_requests`를 검색 횟수로 읽습니다. 출처는 위 Observability 절의 공통 출처 규칙을 적용합니다.
3. 검색이 실제로 일어났고 요약이 비어 있지 않으면 근거와 정규화된 출처를 별도 `[UNTRUSTED CONTEXT]` 메시지로 마지막 user 메시지 앞에 넣습니다. 최종 토큰 preflight 및 압축은 이 문맥을 포함합니다. 답변 completion 이후 관측된 검색 횟수·출처를 기존 렌더링 경로에 전달합니다.
4. grounding 실패·timeout·검색 후 빈 근거이면 같은 provider의 답변 생성을 계속하되 외부 근거를 검증하지 못했음을 명시하고 `web_search_grounding_failed`와 metric에 기록합니다. 실제 검색이 없으면 `web_search_grounding_skipped`로 기록하고 검색 미실행 상태만 전달합니다. 어느 경우도 대상 정보가 존재하지 않는다는 근거로 사용하지 않습니다.

답변 completion 자체는 `native`와 독립입니다. `AllowWebSearch`는 이 모드에서 켜지지 않으며, 재시도·캐시·fallback provider는 없습니다.

### Timeout budget

ask worker profile의 `command.ask_timeout_ms`는 `AI_STREAM_TIMEOUT + CLEANUP + WEB_SEARCH_GROUNDING_TIMEOUT` 이상이어야 하며, 기동 시 `workerbudget.ValidateAskTimeout`이 이를 검증합니다. grounding이 있으면 generation timeout도 그만큼 늘어납니다.

### Observability

- `chat_bot_web_search_grounding_total{status="succeeded|no_search|failed"}`: grounding 호출 결과.
- `chat_bot_web_search_tool_calls_total`: grounding에서 관측한 `web_search_requests`가 기존 counter에 더해집니다.
- provider 오류는 HTTP status와 `error.type`만 로그와 오류 문구에 남기며, 공급자가 제어하는 `error.message`와 API key는 노출하지 않습니다.
