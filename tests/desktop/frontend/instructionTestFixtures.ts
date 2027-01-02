import type { BuiltinInstruction, InstructionBook, InstructionPreview, InstructionSettingsV2 } from '../../../apps/desktop/src/contracts';

export const testBuiltins: BuiltinInstruction[] = [
  { id: 'tracker-v1', title: 'Проект и трекер', text: 'Правило трекера\n' },
  { id: 'workflow-v1', title: 'Работа и итог', text: 'Правило итога\n' },
  { id: 'revisions-v1', title: 'Версии и доступ', text: 'Правило версий\n' },
  { id: 'categories-v1', title: 'Неактивные задачи и идеи', text: 'Правило категорий\n' },
];

export const testBook: InstructionBook = {
  modules: [
    { kind: 'builtin', id: 'tracker-v1', enabled: true },
    { kind: 'builtin', id: 'workflow-v1', enabled: false },
    { kind: 'builtin', id: 'revisions-v1', enabled: false },
    { kind: 'builtin', id: 'categories-v1', enabled: false },
  ],
};

export function testGlobal(book = testBook, etag = 'global'): InstructionSettingsV2 {
  return { project_id: null, etag, value: { scope: 'global', book }, global: null, builtins: testBuiltins };
}

export function previewTestBook(book: InstructionBook): InstructionPreview {
  return { text: book.modules.filter(module => module.enabled)
    .map(module => module.kind === 'builtin' ? testBuiltins.find(item => item.id === module.id)?.text : module.text)
    .join(''), error: null };
}
