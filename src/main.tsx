import { createRoot } from 'react-dom/client';
import { App } from './app/App';
import { loadStartupConfig } from './shared/startup';
import { bindTheme } from './shared/theme';
// One file of tokens, then one file per area. No file relies on overriding another.
import './styles/tokens.css';
import './styles/base.css';
import './styles/shell.css';
import './styles/project-tabs.css';
import './styles/pane.css';
import './styles/list.css';
import './styles/menus.css';
import './styles/dialogs.css';
import './styles/status-bar.css';

bindTheme();

void loadStartupConfig().then(startup => {
  const root = document.getElementById('root');
  if (root) createRoot(root).render(<App startup={startup} />);
});
