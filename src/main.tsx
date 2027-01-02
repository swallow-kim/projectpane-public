import { createRoot } from 'react-dom/client';
import { App } from './app/App';
import { loadStartupConfig } from './shared/startup';
import { bindTheme } from './shared/theme';
import { desktop } from './shared/ipc';
import { bindWindowTheme } from './shared/window-ipc';
import { bindClientErrorLog } from './shared/client-log';
import { beginIn } from './shared/i18n';
// One file of tokens, then one file per area. No file relies on overriding another.
import './styles/tokens.css';
import './styles/base.css';
import './styles/shell.css';
import './styles/project-tabs.css';
import './styles/pane.css';
import './styles/list.css';
import './styles/tree.css';
import './styles/menus.css';
import './styles/dialogs.css';
import './styles/status-bar.css';

bindClientErrorLog();
bindTheme();
// The native title bar is drawn light or dark like the page, at startup and whenever Settings changes the theme.
if (desktop) bindWindowTheme();

void loadStartupConfig().then(startup => {
  if (startup.firstLanguage) beginIn(startup.firstLanguage);
  const root = document.getElementById('root');
  if (root) createRoot(root).render(<App startup={startup} />);
});
