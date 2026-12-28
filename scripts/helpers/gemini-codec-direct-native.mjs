import { createDirectNativeBinding } from './direct-native-binding.mjs';

const { nativeFn, parseNativeRecord } = createDirectNativeBinding(
  ['sharedmodule/llmswitch-core/dist/native/router_hotpath_napi.node'],
  { unwrapError: true },
);

export function buildOpenAIChatFromGeminiRequest(payload, options = {}) {
  return parseNativeRecord(
    nativeFn('runGeminiOpenaiRequestCodecJson')(
      JSON.stringify(payload ?? {}),
      JSON.stringify(options ?? {}),
    ),
    'runGeminiOpenaiRequestCodecJson',
  );
}

export function buildOpenAIChatFromGeminiResponse(payload, options = {}) {
  const result = parseNativeRecord(
    nativeFn('runGeminiOpenaiResponseCodecJson')(
      JSON.stringify(payload ?? {}),
      JSON.stringify(options ?? {}),
    ),
    'runGeminiOpenaiResponseCodecJson',
  );
  const error = result.__providerProtocolError;
  if (error && typeof error === 'object' && !Array.isArray(error)) {
    throw new Error(String(error.message ?? 'Gemini provider protocol error'));
  }
  return result;
}

export function buildGeminiFromOpenAIChat(payload, options = {}) {
  return parseNativeRecord(
    nativeFn('runGeminiFromOpenaiChatCodecJson')(
      JSON.stringify(payload ?? {}),
      JSON.stringify(options ?? {}),
    ),
    'runGeminiFromOpenaiChatCodecJson',
  );
}
