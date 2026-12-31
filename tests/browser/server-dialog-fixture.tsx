import { createRoot } from 'react-dom/client';
import { ServerDialog } from '../../src/features/remote/ServerDialog';

// Shows the dialog for a server that is in the list already over the app: `window.serverRow` is that server.
const root = createRoot(document.body.appendChild(document.createElement('div')));
root.render(<ServerDialog row={Reflect.get(window, 'serverRow')} close={() => root.unmount()} />);
