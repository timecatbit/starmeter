"""Read Claude Desktop's own registry and quota snapshots; never read credentials."""
import hashlib
import json
import math
import os
from pathlib import Path
import re
import time

UUID = re.compile(r'[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}', re.I)
WINDOWS = {'fh':'5 小时', 'sd':'本周', 'so':'Opus 本周', 'sn':'Sonnet 本周',
           'cw':'Cowork 本周', 'oa':'其他应用本周'}


def read_object(path, limit=10*1024*1024):
    try:
        with Path(path).open('rb') as handle:
            raw=handle.read(limit+1)
        if len(raw)>limit:return {}
        value=json.loads(raw)
        return value if isinstance(value,dict) else {}
    except (OSError,ValueError):return {}


def default_root(home):
    if os.name=='nt':
        home=Path(home)
        roaming=Path(os.environ.get('APPDATA') or home/'AppData/Roaming')
        local=Path(os.environ.get('LOCALAPPDATA') or home/'AppData/Local')
        classic=roaming/'Claude';packages=local/'Packages'
        roots=[classic,*(path for family in ('Claude_*','AnthropicPBC.Claude_*')
                         for path in sorted(packages.glob(family+'/LocalCache/Roaming/Claude')))]
        candidates=[]
        for root in roots:
            stamps=[]
            for name in ('config.json','claude-code-sessions','plan-usage-history.json'):
                try:stamps.append((root/name).stat().st_mtime)
                except OSError:pass
            if stamps:candidates.append((max(stamps),root))
        return max(candidates,key=lambda pair:pair[0])[1] if candidates else classic
    return Path(home)/'Library/Application Support/Claude'


def registry_files(root):
    # Only the app's registry, never recursive scans of Cowork workspaces.
    root=Path(root)
    account=read_object(root/'config.json').get('lastKnownAccountUuid')
    base=root/'claude-code-sessions'
    if isinstance(account,str) and UUID.fullmatch(account):
        return sorted((base/account).glob('*/*.json'))
    return sorted(base.glob('*/*/*.json'))


def registered_ids(root):
    ids=set()
    for path in registry_files(root):
        row=read_object(path)
        if not row.get('sessionId'):continue
        candidates=[row.get(k) for k in ('sessionId','cliSessionId','unarchivedCliSessionId','historyOnlyCliSessionId')]
        previous=row.get('previousCliSessionIds')
        if isinstance(previous,list):candidates+=previous
        ids.update(v for v in candidates if isinstance(v,str) and UUID.fullmatch(v))
    return ids


def session_settings(root, since):
    """The Claude App's title and reasoning effort for each session it touched since `since`, by the
    transcript's session ID. Only those two fields are kept."""
    found={}
    for path in registry_files(root):
        try:
            if path.stat().st_mtime<since:continue
        except OSError:continue
        row=read_object(path);session=row.get('cliSessionId')
        if not isinstance(session,str) or not UUID.fullmatch(session):continue
        title=row.get('title');effort=row.get('effort')
        found[session]={'title':title.strip() if isinstance(title,str) and title.strip() else None,
                        'effort':effort if isinstance(effort,str) and effort else None}
    return found


def project_roots(home):
    """ccusage-compatible paths, where every Claude Code client keeps its transcripts."""
    home=Path(home);configured=os.environ.get('CLAUDE_CONFIG_DIR','').strip()
    if configured:
        roots=[Path(raw.strip()).expanduser() for raw in configured.split(',') if raw.strip()]
    else:
        xdg=Path(os.environ.get('XDG_CONFIG_HOME') or home/'.config')
        roots=[home/'.claude',xdg/'claude']
    projects=[p if p.name=='projects' else p/'projects' for p in roots]
    # One folder by two names (~/.config/claude a link to ~/.claude) is read once.
    seen=set();result=[]
    for path in projects:
        key=os.path.realpath(path)
        if key not in seen:seen.add(key);result.append(path)
    return result


def jsonl_under(base):
    """Every .jsonl under base, not going into linked folders, as the engine's walk doesn't: a project folder left
    as a link to its old name (the repository renamed) had each transcript read twice."""
    found=[]
    for folder,_,names in os.walk(base):
        for name in names:
            path=Path(folder)/name
            if name.endswith('.jsonl') and path.is_file():found.append(path)
    return found


def transcript_files(root, home):
    """Every Claude Code session counts: the desktop App, VS Code, JetBrains and the terminal all keep
    their transcripts in the shared project folders. The App's own folder adds only sessions it registered."""
    root=Path(root);ids=registered_ids(root);paths=set()
    for base in project_roots(home):
        if base.is_dir():paths.update(jsonl_under(base))
    app=root/'claude-code-sessions'
    if ids and app.is_dir():
        for path in jsonl_under(app):
            if (path.stem in ids or any(part in ids for part in path.relative_to(app).parts[:-1])):
                paths.add(path)
    return sorted(paths),ids


def subscription(root, now=None):
    root=Path(root);now=time.time() if now is None else now
    result={'windows':[], 'state':'暂无本机用量快照', 'stale':True}
    data=read_object(root/'plan-usage-history.json')
    if data.get('version') not in (1,2) or not isinstance(data.get('samples'),list):return result
    rows=[r for r in data['samples'] if isinstance(r,dict) and type(r.get('t')) in (int,float) and
          math.isfinite(r['t']) and 0<r['t']/1000<=now+60]
    orgs={r.get('org') for r in rows if isinstance(r.get('org'),str)}
    # A registry may prove an account boundary, but not which of several orgs is active.
    account=read_object(root/'config.json').get('lastKnownAccountUuid')
    if isinstance(account,str) and UUID.fullmatch(account):
        base=root/'claude-code-sessions'/account
        owned={p.name for p in base.iterdir() if p.is_dir() and UUID.fullmatch(p.name)} if base.is_dir() else set()
        if owned:rows=[r for r in rows if r.get('org') in owned];orgs={r.get('org') for r in rows}
    if len(orgs)>1:return dict(result,state='多个组织，请在 Claude 查看')
    if not rows:return result
    row=max(rows,key=lambda r:r['t'])
    usage=row.get('u') if data['version']==2 else {k:row.get(k) for k in WINDOWS}
    if not isinstance(usage,dict):return result
    windows=[{'label':label,'used':v} for k,label in WINDOWS.items()
             if type(v:=usage.get(k)) in (int,float) and math.isfinite(v) and 0<=v<=100]
    if not windows:return result
    stamp=row['t']/1000;stale=now-stamp>1800
    # The App signs in apart from Claude Code: its sample names its organization and its config the account, so the
    # reading says whose it is the way Claude Code's .claude.json would ("org:account").
    org=row.get('org')
    if isinstance(account,str) and UUID.fullmatch(account) and isinstance(org,str) and UUID.fullmatch(org):
        raw=f'{org}:{account}'.strip().lower()
        result=dict(result,accountFp='acct:'+hashlib.sha256(f'claude-subscription\0{raw}'.encode()).hexdigest()[:12])
    return dict(result,windows=windows,updatedAt=stamp,stale=stale,state='快照待更新' if stale else '已读取本机快照')
