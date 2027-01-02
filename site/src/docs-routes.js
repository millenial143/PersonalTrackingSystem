export const serviceSections = {
  desktop: 'desktop',
  mobile: 'android',
  tls: 'server/caddy',
  sync: 'server/sync',
  asrtls: 'server/whisper',
  whisper: 'server/whisper',
  processor: 'server/processor',
  llmtls: 'server/llm',
  api: 'server/llm',
  ollama: 'server/llm',
}

export const docsHref = section => section ? '#/docs/' + section : '#/docs'
