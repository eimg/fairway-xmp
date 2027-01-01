import { useEffect, useRef, useState } from 'react';
import { Archive, Check, Copy, FolderOpen, RefreshCw, ShieldCheck } from 'lucide-react';
import { invoke } from './bridge';
import type { Ports, Snapshot } from './types';
import './classroom.css';

type Task = (label: string, action: () => Promise<void>) => Promise<void>;
type Props = { data: Snapshot; busy: boolean; run: Task };
type Plan = { changes: { label: string; old: number; next: number }[]; ports: Ports; running: boolean };
export type Inspection = {
  path: string; root: string; name: string; hasRecipe: boolean; composer: boolean; installed: boolean;
  recipe: { webRoot: string; frontController: boolean; php: string; database: string; seed?: string };
  supports: boolean | null; matches: string[]; missing: string[]; env: boolean; entry: boolean;
};
type Entry = { name: string; format: string; time: number; bytes: number; scope?: string; reason?: string; family?: string; verified?: number; restorable: boolean };
type History = { entries: Entry[]; schedule: { days: number; keep: number; error?: string } | null };
const workspace = <T,>(op: string, options = {}) => invoke<T>('workspace_action', { request: { op, ...options } });
const databaseAction = <T,>(op: string, options = {}) => invoke<T>('data_browser', { request: { op, ...options }, id: crypto.randomUUID() });
type Access = { database: string; user: string; password: string; port: number };
export function connectionText(a: Access) {
  return ['DB_CONNECTION=mysql','DB_HOST=127.0.0.1','DB_PORT=' + a.port, 'DB_DATABASE=' + JSON.stringify(a.database), 'DB_USERNAME=' + a.user, 'DB_PASSWORD=' + a.password].join('\n');
}

export function Setup({ data, busy, run, register, settings, start }: Props & {
  register: (project: Inspection) => void; settings: () => void; start: () => void;
}) {
  const [project, setProject] = useState<Inspection>();
  const [db, setDb] = useState('');
  const [plan, setPlan] = useState<Plan>();
  const [message, setMessage] = useState('');
  const [references, setReferences] = useState<string[]>([]);
  const [legacy, setLegacy] = useState(false);
  const [confirmation, setConfirmation] = useState('');
  const ready = data.services.some(s => s.id === 'mysql' && s.ready);
  function inspect(path?: string, save = false) {
    void run(save ? 'Saving recipe…' : 'Checking project…', async () => {
      const folder = path ?? await invoke<string | null>('pick_folder');
      if (!folder) return;
      const result = await workspace<Inspection>(save ? 'recipe' : 'inspect', { path: folder });
      setProject(result);
      if (!path) setDb(result.name.toLowerCase().replace(/[^a-z0-9_]+/g, '_').slice(0, 64));
      setMessage(save ? 'Saved fairway.json in the project folder. Share it with the class alongside your project.' : '');
    });
  }
  function checkAccess(retire = false) {
    void run('Checking database access…', async () => {
      const result = await databaseAction<{ legacy: boolean; message: string }>('teaching_access', { retire, confirmed: retire && confirmation === 'fairway' });
      if (result.legacy) setReferences(await workspace<string[]>('teaching_projects'));
      setLegacy(result.legacy); setConfirmation('');
      setMessage(result.legacy ? 'Global teaching access is still enabled.' : retire ? result.message : 'No global teaching grants detected.');
    });
  }
  return <div className="classroom">
    <div className="page-heading"><div><h1>Project setup</h1><p>Check a folder before running its code.</p></div>
      <button className="primary" disabled={busy} onClick={() => inspect()}><FolderOpen size={15}/>Open project</button></div>
    {message && <p role="status" className="notice success">{message}</p>}
    {project ? <section className="settings-card">
      <h2>{project.name}</h2><p>{project.hasRecipe ? 'Classroom recipe · fairway.json' : 'Suggested settings from this folder'}</p>
      <dl className="path-list">
        <div><dt>Web root</dt><dd>{project.root} · {project.entry ? 'Index found' : 'Check the entry point'}</dd></div>
        <div><dt>PHP {data.phpVersion}</dt><dd>{project.recipe.php} · {project.supports === true ? 'Compatible' : project.supports === null ? 'Verify with Composer' : 'Check PHP version'}{project.matches.length > 0 && ' · Available matches ' + project.matches.join(', ')}</dd></div>
        <div><dt>Extensions</dt><dd>{project.missing.length ? 'Check availability of ' + project.missing.join(', ') : 'Requirements match the bundled list'}</dd></div>
        {project.composer && <div><dt>Dependencies</dt><dd>{project.installed ? 'Autoloader found' : 'Review the project, then run composer install in its terminal.'}</dd></div>}
        <div><dt>Configuration</dt><dd>{project.env ? '.env found' : 'No .env file found'} · {project.recipe.database}</dd></div>
        {project.recipe.seed && <div><dt>Optional seed</dt><dd>{project.recipe.seed} · Review before importing in Browse Data.</dd></div>}
      </dl>
      <div className="button-row"><button className="primary" disabled={busy} onClick={() => register(project)}>Review site</button>
        <button className="secondary" disabled={busy} onClick={() => inspect(project.path)}>Recheck</button>
        <button className="secondary" disabled={busy} onClick={settings}>PHP settings</button>
        {!project.hasRecipe && <button className="secondary" disabled={busy} onClick={() => inspect(project.path, true)}>Save classroom recipe</button>}
        <button className="secondary" disabled={busy} onClick={() => void run('Copying checks…', async () => {
          const { supports, matches, missing, entry, installed } = project;
          await navigator.clipboard.writeText(JSON.stringify({ php: data.phpVersion, supports, matches, missing, entry, installed }, null, 2));
          setMessage('Copied readiness checks without paths or credentials.');
        })}>Copy readiness report</button>
      </div>
    </section> : <section className="settings-card"><h2>Open an assignment or an existing app</h2><p>Choose the project folder. Fairway reads Composer requirements and an optional fairway.json recipe. Review the suggested web root, PHP version and database before making changes.</p></section>}
    <section className="settings-card"><h2>Project database</h2>
      <p>Each project account is limited to one database. Copy its settings to your private .env file. Keep passwords out of source control.</p>
      {ready ? <>
        <div className="button-row"><input aria-label="Project database" maxLength={64} placeholder="Database name" value={db} onChange={e => setDb(e.target.value)} disabled={busy}/>
          <button className="secondary" disabled={busy || !db.trim()} onClick={() => void run('Creating database…', async () => {
            await databaseAction('create_database', { database: db }); setMessage('Created ' + db + '. Copy its connection settings next.');
          })}>Create database</button>
          <button className="secondary" disabled={busy || !db.trim()} onClick={() => void run('Checking account…', async () => {
            const account = await databaseAction<Access>('project_access', { database: db });
            await navigator.clipboard.writeText(connectionText(account));
            setMessage('Connection verified. Private settings copied for ' + db + '.');
          })}><Copy size={14}/>Copy connection</button></div>
        <button className="text-link" disabled={busy} onClick={() => checkAccess()}>Check legacy teaching account</button>
        {legacy && <div className="caution"><p>Registered sites with DB_USERNAME=fairway in .env • {references.join(', ') || 'None detected'}. Check other connection files manually.</p><p>Existing projects using fairway outside its own database will lose access. Update their connection settings first. Type fairway to remove global privileges from both local teaching accounts.</p>
          <input aria-label="Confirm teaching account" value={confirmation} onChange={e => setConfirmation(e.target.value)}/>
          <button className="secondary" disabled={busy || confirmation !== 'fairway'} onClick={() => checkAccess(true)}>Remove global grants</button></div>}
      </> : <button className="secondary" disabled={busy} onClick={start}>Start MySQL</button>}
    </section>
    <section className="settings-card"><h2>Port conflicts</h2><p>Check ports before starting services. Fairway keeps the current ports until you approve new ones.</p>
      <div className="button-row"><button className="secondary" disabled={busy} onClick={() => void run('Checking ports…', async () => setPlan(await workspace<Plan>('conflicts')))}>Check ports</button>
      {plan && !!plan.changes.length && <button className="primary" disabled={busy || plan.running || data.services.some(s => s.running)} onClick={() => void run('Applying ports…', async () => {
        const result = await workspace<{message: string}>('repair',{ ports: plan.ports });
        setPlan(undefined); setMessage(result.message);
      })}>Apply and start all</button>}</div>
      {plan && <p>{plan.changes.length ? plan.changes.map(c => c.label + ' ' + c.old + ' → ' + c.next).join(' · ') : 'No changes suggested for stopped services.'}
        {plan.running && ' Stop services and check again before changing ports.'}</p>}
      {plan && !!plan.changes.length && <p>Update URLs and connection settings for affected projects. Website http://127.0.0.1:{plan.ports.website}/ · phpMyAdmin http://127.0.0.1:{plan.ports.phpmyadmin}/ · Mail http://127.0.0.1:{plan.ports.mail}/ · MySQL {plan.ports.mysql} · SMTP {plan.ports.smtp}</p>}
    </section>
  </div>;
}

export function Backups({ data, busy, run, open, start }: Props & { open: () => void; start: () => void }) {
  const [history, setHistory] = useState<History>();
  const [error, setError] = useState('');
  const [days, setDays] = useState(0);
  const [keep, setKeep] = useState(0);
  const [selected, setSelected] = useState('');
  const [confirm, setConfirm] = useState('');
  const [message, setMessage] = useState('');
  const ready = data.services.some(s => s.id === 'mysql' && s.ready);
  const stopped = data.services.every(s => !s.running);
  const generation = useRef(0);
  async function load() {
    const request = ++generation.current;
    try {
      const h = await workspace<History>('history');
      if (request !== generation.current) return;
      setHistory(h); setDays(h.schedule?.days ?? 0); setKeep(h.schedule?.keep ?? 0); setError('');
    } catch (reason) { if (request === generation.current) setError(String(reason)); }
  }
  useEffect(() => { const timer = setTimeout(() => void load(), 0); return () => { clearTimeout(timer); generation.current++; }; }, []);
  function recover(name: string, restore = false) {
    void run(restore ? 'Restoring databases…' : 'Verifying on a separate server…', async () => {
      setMessage('');
      const result = await workspace<{message: string; schemas: string[]}>(restore ? 'restore' : 'verify', { name, confirm });
      setSelected(''); setConfirm(''); setMessage(result.message + ' Databases • ' + result.schemas.join(', '));
      await load();
    });
  }
  return <div className="classroom">
    <div className="page-heading"><div><h1>Backups</h1><p>Keep a separate copy of your code and database backups off this device.</p></div>
      {ready ? <button className="primary" disabled={busy} onClick={() => void run('Backing up databases…', async () => {
        await invoke<string>('backup_database'); setMessage('Database backup saved.'); await load();
      })}><Archive size={14}/>Back up now</button> : <button className="secondary" disabled={busy} onClick={start}>Start MySQL</button>}</div>
    {error && <p role="alert">{error}</p>}{message && <p role="status" className="notice success">{message}</p>}
    <section className="settings-card"><h2>Automatic backups</h2>
      <p>Runs while Fairway and MySQL are running. Only older scheduled copies are removed when you choose a limit.</p>
      {history?.schedule?.error && <p role="alert">{history.schedule.error}</p>}
      <div className="button-row"><select aria-label="Backup frequency" value={days} onChange={e => setDays(Number(e.target.value))}><option value={0}>Off</option><option value={1}>Daily</option><option value={7}>Weekly</option></select>
        <select aria-label="Retention" value={keep} onChange={e => setKeep(Number(e.target.value))}>{[0,3,7,14,30].map(n => <option key={n} value={n}>{n ? 'Keep last ' + n : 'Keep all'}</option>)}</select>
        <button className="secondary" disabled={busy || !history} onClick={() => void run('Saving schedule…', async () => {
          await workspace('schedule', { days, keep }); await load(); setMessage('Schedule saved.');
        })}>Save schedule</button></div></section>
    <section className="settings-card"><div className="button-row"><h2>Backup history</h2>
      <button className="secondary" disabled={busy} onClick={open}><FolderOpen size={14}/>Open folder</button>
      <button className="secondary" disabled={busy} onClick={() => void load()}><RefreshCw size={14}/>Refresh</button></div>
      <p>Verify a full backup before restoring. Fairway checks the file and loads it on a separate MySQL server. For individual exports use Browse Data.</p>
      {history?.entries.length === 0 && <p>No completed backups yet.</p>}
      {history?.entries.map(entry => <article className="backup-record" key={entry.name}>
        <strong>{entry.reason ?? entry.format} · {new Date(entry.time*1000).toLocaleString()}</strong>
        <code>{entry.name}</code>
        <p>{entry.scope ?? entry.format} {entry.family && '· MySQL ' + entry.family} · {entry.format === 'Physical upgrade' ? 'Use the included recovery instructions' : (entry.bytes/1048576).toFixed(2) + ' MiB'}</p>
        {entry.format !== 'Physical upgrade' && <button className="secondary" disabled={busy} onClick={() => void run('Copying backup…', async () => {
          const folder = await invoke<string | null>('pick_folder');
          if (folder) setMessage((await workspace<{message: string}>('copy', { name: entry.name, folder })).message);
        })}>Copy to folder</button>}
        {entry.restorable && <div className="button-row"><button className="secondary" disabled={busy} onClick={() => recover(entry.name)}><ShieldCheck size={15}/>Verify</button>
          {!!entry.verified && <><Check size={14}/>Verified {new Date(entry.verified*1000).toLocaleDateString()}
          <button className="secondary" disabled={busy} onClick={() => {setSelected(entry.name);setConfirm('');}}>Restore…</button></>}</div>}
        {selected === entry.name && <div className="caution"><p>Stop all services first. This replaces all databases with the verified copy. The previous MySQL folder is kept for recovery. Custom accounts and grants are excluded. Type the full backup filename to confirm.</p>
          <input aria-label="Confirm backup filename" value={confirm} onChange={e => setConfirm(e.target.value)}/>
          <div className="button-row"><button className="secondary" onClick={() => setSelected('')} disabled={busy}>Cancel</button><button className="primary" disabled={busy || !stopped || confirm !== entry.name} onClick={() => recover(entry.name, true)}>Restore all databases</button></div></div>}
      </article>)}
    </section>
  </div>;
}
