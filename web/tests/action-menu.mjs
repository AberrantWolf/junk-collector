import { build } from 'esbuild';
import { chromium, expect } from './support/browser.mjs';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
const web = path.resolve(import.meta.dirname, '..');
const bundled = await build({
  stdin: {
    contents: `import React,{useState} from './src/shared/runtime';import {createRoot} from 'react-dom/client';import ActionMenu from './src/shared/action-menu';import {useDialogDismiss} from './src/shared/dialog';function App(){const [open,setOpen]=useState(true),[count,setCount]=useState(0);const dialog=useDialogDismiss(()=>setOpen(false),open);return <><p role="status">Actions: {count}</p>{open&&<section role="dialog" aria-label="Editor" ref={dialog.ref}><button className="close" onClick={()=>setOpen(false)}>Close</button><ActionMenu label="Track actions"><button onClick={()=>setCount(value=>value+1)}>Add to queue</button></ActionMenu></section>}</>;}createRoot(document.getElementById('root')).render(<App/>);`,
    resolveDir: web,
    loader: 'tsx',
  },
  bundle: true,
  write: false,
  format: 'iife',
  jsxFactory: 'React.createElement',
  jsxFragment: 'React.Fragment',
  tsconfig: path.join(web, 'tsconfig.json'),
});
const css = await readFile(path.join(web, 'dist/app.css'), 'utf8');
const server = createServer((_request, response) => {
  response.setHeader('Content-Type', 'text/html');
  response.end(
    `<style>${css}</style><div id="root"></div><script>${bundled.outputFiles[0].text}</script>`,
  );
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
let browser;
try {
  browser = await chromium.launch({ headless: true });
  const page = await browser.newPage();
  await page.goto(`http://127.0.0.1:${server.address().port}`);
  const editor = page.getByRole('dialog', { name: 'Editor' }),
    trigger = page.getByRole('button', { name: 'Track actions' }),
    action = page.getByRole('button', { name: 'Add to queue' });
  await trigger.focus();
  await page.keyboard.press('Enter');
  await expect(action).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(action).toBeHidden();
  await expect(editor).toBeVisible();
  await expect(trigger).toBeFocused();
  await trigger.click();
  await action.click();
  await expect(page.getByRole('status')).toHaveText('Actions: 1');
  await expect(action).toBeHidden();
  await trigger.click();
  await page.getByRole('status').click();
  await expect(action).toBeHidden();
  await trigger.focus();
  await page.keyboard.press('Escape');
  await expect(editor).toBeHidden();
  console.log(
    'Native overflow actions passed: keyboard opening, Escape preserves editor and restores focus, action executes and dismisses, outside click dismisses, editor closes separately.',
  );
} finally {
  await browser?.close();
  await new Promise((resolve) => server.close(resolve));
}
