import { useId, useLayoutEffect, useRef, useState } from 'react';
import { t, useLanguage } from '../../shared/i18n';
import { splitRenameName } from '../operations/rename-name';
import { ROW_HEIGHT } from './fixed-list';

/** Why a name was not applied, in the language shown now. */
export type RenameRefusal = () => string;
export type RenameEntry = { readonly id: string; readonly name: string; readonly kind: 'file' | 'folder' };
export type InlineRename = {
  readonly entry: RenameEntry;
  /** Applies a changed name; answers why it could not. */
  readonly apply: (name: string) => Promise<RenameRefusal | null>;
  readonly close: () => void;
  /** Reports a refusal once the field is gone. */
  readonly refused: (refusal: RenameRefusal) => void;
};

/**
 * The name of an entry as a field over its row. It is not part of the row, which is drawn again
 * on a refresh and not at all when scrolled away, so what was typed stays.
 */
export function RenameField({ entry, apply, close, refused, index, returnFocus }: InlineRename & { readonly index: number; readonly returnFocus: () => void }) {
  useLanguage();
  const [name, setName] = useState(entry.name);
  const [refusal, setRefusal] = useState<RenameRefusal | null>(null);
  const [sending, setSending] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const reason = useRef<HTMLParagraphElement>(null);
  // Set when the field is done, so the loss of focus that follows does not apply the name again.
  const ended = useRef(false);
  const id = useId();
  useLayoutEffect(() => {
    input.current?.focus({ preventScroll: true });
    input.current?.setSelectionRange(0, splitRenameName(entry.name, entry.kind === 'folder').stem.length);
    return () => {
      ended.current = true;
      // The entry is gone or the pane moved on: the keyboard does not stay with the field.
      if (document.activeElement === input.current) returnFocus();
    };
  }, []);
  useLayoutEffect(() => { if (refusal) reason.current?.scrollIntoView({ block: 'nearest' }); }, [refusal]);
  const finish = () => {
    ended.current = true;
    if (document.activeElement === input.current) returnFocus();
    close();
  };
  const enter = async () => {
    if (ended.current || sending) return;
    if (name === entry.name) { finish(); return; }
    setSending(true);
    const answer = await apply(name);
    if (ended.current) { if (answer) refused(answer); return; }
    setSending(false);
    if (answer && document.activeElement === input.current) { setRefusal(() => answer); return; }
    finish();
    if (answer) refused(answer);
  };
  const leave = () => {
    // When the whole window loses the focus the field keeps its place in it.
    if (ended.current || sending || document.activeElement === input.current) return;
    finish();
    if (name && name !== entry.name) void apply(name).then(answer => { if (answer) refused(answer); });
  };
  return <div className="rename-row" style={{ height: ROW_HEIGHT, transform: `translateY(${index * ROW_HEIGHT}px)` }}
    onPointerDown={event => event.stopPropagation()} onClick={event => event.stopPropagation()} onDoubleClick={event => event.stopPropagation()} onContextMenu={event => event.stopPropagation()}>
    <input ref={input} className="rename-field" aria-label={t("새 이름", "New name")} aria-invalid={refusal !== null} aria-describedby={refusal ? `${id}-reason` : undefined}
      value={name} readOnly={sending} maxLength={255} autoComplete="off" spellCheck={false}
      onChange={event => { setName(event.target.value); setRefusal(null); }} onBlur={leave}
      onKeyDown={event => {
        if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
        // The Korean input method ends its composition on Enter and passes the key on; elsewhere the
        // app holds that second key back (ImeShortcutGuard), here it applies the name as in Explorer.
        if (event.key === 'Enter') { event.preventDefault(); if (!event.repeat) void enter(); }
        // Once the name was sent nothing can be cancelled, so the field stays until the answer.
        else if (event.key === 'Escape' && !event.defaultPrevented) { event.preventDefault(); if (!sending) finish(); }
      }} />
    {refusal && <p ref={reason} id={`${id}-reason`} className="rename-reason" role="alert">{refusal()}</p>}
  </div>;
}
