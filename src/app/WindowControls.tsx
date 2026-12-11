import { useEffect, useRef, useState, type MouseEvent } from 'react';
import { listen } from '@tauri-apps/api/event';
import { t, useLanguage } from '../shared/i18n';
import { CloseWindowIcon, MaximizeWindowIcon, MinimizeWindowIcon, RestoreWindowIcon } from '../shared/icons';
import { closeWindow, minimizeWindow, showWindowMenu, startWindowDrag, toggleMaximizeWindow, windowMaximized } from '../shared/window-ipc';

/**
 * The custom title bar: the top row of the page is the window's title bar.
 *
 * - Empty parts of the row carry `data-tauri-drag-region` (bare: only a press on that
 *   element itself counts). Tauri's own page script then drags the window on a press and
 *   maximizes or restores it on a double press, so Windows moves the window and Aero Snap
 *   (drag to an edge, Win+arrows) works as with a native title bar.
 * - A right-click there, or Alt+Space anywhere, opens the Windows window menu.
 * - The window buttons sit at the right end, 46px wide as in Windows.
 */
export const DRAG_REGION = { 'data-tauri-drag-region': '' } as const;

/** Opens the window menu for a right-click on an empty part of the title bar. */
export function titleBarContextMenu(event: MouseEvent<HTMLElement>) {
  const target = event.target as HTMLElement | null;
  if (!target?.hasAttribute('data-tauri-drag-region')) return;
  event.preventDefault();
  void showWindowMenu();
}

/** Whether the window is the active one, so the title bar can dim its text when it is not. */
export function useWindowActive(): boolean {
  const [active, setActive] = useState(() => document.hasFocus());
  useEffect(() => {
    const focus = () => setActive(true), blur = () => setActive(false);
    window.addEventListener('focus', focus);
    window.addEventListener('blur', blur);
    return () => { window.removeEventListener('focus', focus); window.removeEventListener('blur', blur); };
  }, []);
  return active;
}

/** Minimize, maximize or restore, and close: the right end of the title bar. */
export function WindowControls() {
  useLanguage();
  const [maximized, setMaximized] = useState(false);
  const root = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    let disposed = false;
    const read = () => { void windowMaximized().then(value => { if (!disposed && value !== null) setMaximized(value); }); };
    read();
    // Maximizing, restoring and snapping all resize the window; the button follows its state.
    let stop: (() => void) | null = null;
    listen('tauri://resize', read).then(unlisten => { if (disposed) unlisten(); else stop = unlisten; }, () => {});
    return () => { disposed = true; stop?.(); };
  }, []);
  useEffect(() => {
    // Alt+Space opens the window menu under the title bar, as on a native title bar.
    const keydown = (event: KeyboardEvent) => {
      if (!event.altKey || event.ctrlKey || event.shiftKey || event.metaKey || event.code !== 'Space') return;
      event.preventDefault(); event.stopPropagation();
      const bar = root.current?.closest('header')?.getBoundingClientRect();
      void showWindowMenu({ x: 0, y: bar ? bar.bottom : 0 });
    };
    window.addEventListener('keydown', keydown, true);
    return () => window.removeEventListener('keydown', keydown, true);
  }, []);
  useEffect(() => {
    // A modal dialog makes the rest of the page inert and lays its backdrop over the title bar, so the bar would
    // stop moving, maximizing and closing the window. A press on the backdrop where the bar is does it instead,
    // as a native title bar stays usable while a dialog is open.
    const overBar = (event: globalThis.MouseEvent) => {
      const target = event.target;
      if (!(target instanceof HTMLDialogElement) || !target.open || !target.matches(':modal')) return null;
      const box = target.getBoundingClientRect();
      if (event.clientX >= box.left && event.clientX < box.right && event.clientY >= box.top && event.clientY < box.bottom) return null;
      const bar = root.current?.closest('header')?.getBoundingClientRect();
      if (!bar || event.clientY < bar.top || event.clientY >= bar.bottom) return null;
      const button = [...(root.current?.querySelectorAll<HTMLButtonElement>('.window-button') ?? [])].find(button => {
        const rect = button.getBoundingClientRect();
        return event.clientX >= rect.left && event.clientX < rect.right;
      });
      return { button: button ?? null };
    };
    const mousedown = (event: globalThis.MouseEvent) => {
      const hit = overBar(event);
      if (!hit || hit.button || event.button !== 0) return;
      event.preventDefault();
      if (event.detail === 2) void toggleMaximizeWindow(); else if (event.detail === 1) void startWindowDrag();
    };
    const click = (event: globalThis.MouseEvent) => {
      const hit = overBar(event);
      if (!hit?.button) return;
      event.preventDefault();
      hit.button.click();
    };
    document.addEventListener('mousedown', mousedown, true);
    document.addEventListener('click', click, true);
    return () => { document.removeEventListener('mousedown', mousedown, true); document.removeEventListener('click', click, true); };
  }, []);
  const minimize = t("최소화", "Minimize");
  const maximize = maximized ? t("이전 크기로 복원", "Restore") : t("최대화", "Maximize");
  const close = t("닫기", "Close");
  return <div className="window-controls" ref={root} role="group" aria-label={t("창", "Window")}>
    <button type="button" className="window-button" aria-label={minimize} title={minimize} onClick={() => { void minimizeWindow(); }}>
      <MinimizeWindowIcon /></button>
    <button type="button" className="window-button" data-window-state={maximized ? 'maximized' : 'normal'} aria-label={maximize} title={maximize}
      onClick={() => { void toggleMaximizeWindow(); }}>{maximized ? <RestoreWindowIcon /> : <MaximizeWindowIcon />}</button>
    <button type="button" className="window-button window-button--close" aria-label={close} title={close} onClick={() => { void closeWindow(); }}>
      <CloseWindowIcon /></button>
  </div>;
}
