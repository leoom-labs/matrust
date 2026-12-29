// Chromium can lose the text node anchoring an insertion into an empty
// textarea. After Select All → Cut → Undo, undoing the paste then leaves
// some or all of it behind. Follow only these two native history entries.
// Never cancel history events or replay clipboard content over a new edit.
export function trackEmptyPaste(editor: HTMLTextAreaElement) {
  let pasted = '';
  let position = 0; // 0 before paste, 1 pasted, 2 cut or edited. Negative is earlier history.
  let after: string | undefined;
  let repaired = false;
  let transition = '';
  function expectedText() {
    if (position === 2) return after;
    return position === 1 ? pasted : '';
  }
  function reset() {
    pasted = '';
    after = undefined;
    transition = '';
    repaired = false;
  }
  function remember() {
    reset();
    pasted = editor.value;
    position = 1;
  }
  editor.addEventListener('beforeinput', event => {
    transition = '';
    if (!event.isTrusted || event.isComposing || event.defaultPrevented) return;
    const type = event.inputType;
    if (type === 'insertFromPaste' && !editor.value) {
      transition = type;
    } else if (pasted && (position < 0 || editor.value === expectedText())) {
      if (after !== undefined && (type === 'historyUndo' || type === 'historyRedo')) transition = type;
      // Typing after Redo replaces the cut on the native redo stack.
      else if (repaired && type === 'insertText' && (position === 1 || (position === 2 && after))) transition = type;
      else if (position === 1 && type.startsWith('delete') &&
          editor.selectionStart === 0 && editor.selectionEnd === pasted.length) transition = 'delete';
    }
  });
  editor.addEventListener('input', event => {
    const action = transition;
    transition = '';
    if (!event.isTrusted || event.isComposing || !action) return reset();
    if (action === 'delete' && event.inputType.startsWith('delete') && !editor.value) {
      after = '';
      position = 2;
      return;
    }
    if (action !== event.inputType) return reset();
    if (action === 'insertFromPaste') return remember();
    if (action === 'insertText') {
      after = editor.value;
      position = 2;
      return;
    }
    const undo = action === 'historyUndo';
    position += undo ? -1 : 1;
    if (position < 0) return;
    const actual = editor.value;
    if (position > 2 || (position === 0 && !undo && actual)) return reset();
    const expected = expectedText();
    if (expected === undefined) return reset();
    if (actual === expected) return;
    // Only a confirmed failed Undo may start a repair. Once corrected,
    // the native stack still advances but can leave the text unchanged.
    // A native multiline paste can leave just its first text node or BR.
    if (position === 0 && undo && (actual === pasted || actual === (pasted.split('\n', 1)[0] || '\n'))) repaired = true;
    else if (position === 1 && undo && after) return reset();
    else if (!repaired || actual !== (position === 1 ? '' : pasted)) return reset();
    editor.setRangeText(expected, 0, actual.length, undo ? 'select' : 'end');
  });
  return { reset, remember };
}
