"""Read-only local harness adapters. Persist only usage counters, never message bodies.

Codex delta/rollout rules adapted from ccusage (MIT), 615bd802. See CCUSAGE_LICENSE.
"""
from functools import lru_cache
import hashlib
import json
import math
import os
from pathlib import Path
import re
import queue
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
from datetime import datetime, timezone

from urllib.parse import unquote
from swiftbar_claude_usage import reasoning_effort
import swiftbar_archive as kept
import swiftbar_projects
import swiftbar_sessions
from swiftbar_time import parse_iso
from swiftbar_runtime import activate_vendor, cli_args, quiet_subprocess


def number(value):
    try:
        value = float(value)
        return value if math.isfinite(value) and value >= 0 else 0
    except (TypeError, ValueError):
        return 0


def stamp(value):
    if isinstance(value, (int, float)):
        return value / 1000 if value > 1e11 else value
    return parse_iso(value).timestamp()


SERVICE_TIERS = {'default': 'standard', 'standard': 'standard', 'fast': 'fast', 'priority': 'fast', 'flex': 'flex', 'ultrafast': 'ultrafast'}
PRICING = {}
# Set by the plugin: newer tables downloaded into the user's settings folder.
PRICING_OVERRIDE = None
RATE_KEYS = ('input', 'output', 'cacheRead', 'cacheWrite')


def rate(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value) and 0 <= value <= 10000


def valid_rates(price):
    if not isinstance(price, dict) or not all(rate(price.get(k)) for k in RATE_KEYS): return False
    tier = price.get('longContext')
    return tier is None or (isinstance(tier, dict) and all(rate(tier.get(k)) for k in RATE_KEYS)
                            and isinstance(tier.get('threshold'), int) and tier['threshold'] > 0)


def valid_pricing(name, data):
    """Downloaded tables are data only: every field is checked before a single price is used."""
    if not isinstance(data, dict) or not isinstance(data.get('source'), dict): return False
    if not re.fullmatch(r'[0-9a-f]{40}', str(data['source'].get('commit', ''))): return False
    models = data.get('models')
    if not isinstance(models, dict) or not 0 < len(models) <= 5000: return False
    if not all(isinstance(k, str) and 0 < len(k) <= 200 and valid_rates(v) for k, v in models.items()): return False
    if name == 'codex-pricing.json':
        aliases, fallbacks, multipliers = data.get('aliases'), data.get('autoReviewFallbacks'), data.get('multipliers')
        if not isinstance(aliases, dict) or not all(isinstance(k, str) and isinstance(v, str) for k, v in aliases.items()): return False
        if not isinstance(fallbacks, list) or not all(isinstance(r, dict) and isinstance(r.get('model'), str)
                                                       and re.fullmatch(r'\d{4}-\d{2}-\d{2}', str(r.get('releasedOn', ''))) for r in fallbacks): return False
        if not isinstance(multipliers, dict) or not all(isinstance(t, dict) and all(isinstance(m, str) and rate(v) and 0 < v <= 100 for m, v in t.items())
                                                         for t in multipliers.values()): return False
    return True


def committed(table):
    """A table's stamp: ccusage's commit time, or a second past the last stamp when models.dev added a model
    ccusage has not picked up yet. Installed plugins keep the copy with the latest; 0 when unknown."""
    try: return parse_iso(str(((table or {}).get('source') or {}).get('committedAt') or '')).timestamp()
    except ValueError: return 0


def pricing(name):
    """codex-pricing.json or model-pricing.json from scripts/update_pricing.py: the newest valid
    copy among the one installed with the plugin and the one downloaded later."""
    if name not in PRICING:
        tables = []
        for folder in (Path(sys._MEIPASS)/'lib' if hasattr(sys,'_MEIPASS') else Path(__file__).parent, PRICING_OVERRIDE):
            if not folder: continue
            try: data = json.loads((Path(folder)/name).read_text(encoding='utf-8'))
            except (OSError, ValueError): continue
            if valid_pricing(name, data): tables.append(data)
        PRICING[name] = max(tables, key=committed, default={})
    return PRICING[name]


def priced(price, event, multiplier=1.0):
    inputs, cached, output, writes = (number(event.get(k)) for k in ('input', 'cached', 'output', 'writes'))
    # Each event is one request, so its own context size selects the long-context tier.
    tier = price.get('longContext')
    if tier and inputs + cached > tier['threshold']: price = tier
    return (inputs*price['input'] + cached*price['cacheRead'] + output*price['output'] + writes*price['cacheWrite']) * multiplier / 1e6


_COLON_TAGS = frozenset({
    'free', 'thinking', 'nitro', 'online', 'exacto', 'extended', 'floor', 'beta', 'preview',
    'fast', 'high', 'medium', 'low', 'xhigh', 'standard', 'flex', 'priority',
})
_TRAILING_MODIFIERS = frozenset({
    'sg', 'cn', 'us', 'eu', 'hk', 'jp', 'kr', 'uk', 'au', 'in', 'global', 'intl', 'east', 'west',
    'low', 'medium', 'high', 'xhigh', 'latest', 'preview', 'exp', 'beta', 'alpha', 'ga', 'original',
    'thinking', 'nothinking', 'free', 'online', 'standard', 'flex', 'priority', 'interactive',
    'abliterated', 'uncensored', 'cyber', 'speed', 'fast', 'economy', 'ultrafast', 'turbo', 'nitro',
})


_BARE_VENDORS = frozenset({
    'deepseek', 'gpt', 'claude', 'gemini', 'grok', 'qwen', 'kimi', 'glm', 'minimax',
    'openai', 'anthropic', 'google', 'meta', 'llama', 'mistral', 'moonshot',
})
_REGION_AREAS = frozenset({'us', 'eu', 'ap', 'cn', 'ca', 'sa', 'me', 'af', 'il'})
_REGION_DIRS = frozenset({'north', 'south', 'east', 'west', 'central', 'northeast', 'northwest', 'southeast', 'southwest'})


def _is_date_tag(segment):
    return len(segment) in (4, 6, 8) and segment.isascii() and segment.isdigit()


def _strip_compound_region(model):
    if '-' not in model:
        return None
    rest, num = model.rsplit('-', 1)
    if not num or len(num) > 2 or not (num.isascii() and num.isdigit()):
        return None
    if '-' not in rest:
        return None
    rest, direction = rest.rsplit('-', 1)
    if direction not in _REGION_DIRS or '-' not in rest:
        return None
    before_area, area = rest.rsplit('-', 1)
    if area in _REGION_AREAS:
        return before_area
    if area == 'gov' and '-' in before_area:
        before_gov, gov_area = before_area.rsplit('-', 1)
        if gov_area in _REGION_AREAS:
            return before_gov
    return None


def _strip_leading_dot_prefix(s):
    if '.' not in s:
        return None
    prefix, rest = s.split('.', 1)
    if len(prefix) >= 2 and all(c.isascii() and (c.isalpha() or c == '_') for c in prefix) and len(rest) >= 3 and rest[0].isascii() and rest[0].isalpha():
        return rest
    return None


def _wrapper_candidates(raw):
    out = []
    def push(value):
        if value and value not in out:
            out.append(value)
    s = str(raw or '').strip().lower()
    push(s)
    if '/' in s:
        s = s.rsplit('/', 1)[-1]
        push(s)
    if '@' in s:
        s = s.split('@', 1)[0]
        push(s)
    while ':' in s:
        head, tail = s.rsplit(':', 1)
        if tail in _COLON_TAGS:
            s = head
            push(s)
        else:
            break
    if ':' in s:
        _, tail = s.rsplit(':', 1)
        if tail:
            s = tail
            push(s)
    while True:
        rest = _strip_leading_dot_prefix(s)
        if rest is None:
            break
        s = rest
        push(s)
    return out


def normalize_model(raw):
    """Fully unwrapped model name for family prefix routing."""
    candidates = _wrapper_candidates(raw)
    return candidates[-1] if candidates else ''


def _swap_version_sep(model, src, dst):
    chars = list(model)
    for i in range(1, len(chars) - 1):
        if chars[i] == src and chars[i - 1].isdigit() and chars[i + 1].isdigit():
            chars[i] = dst
    return ''.join(chars)


def _lookup_exact_or_variant(models, candidate):
    base = re.sub(r'-(?:\d{4}-\d{2}-\d{2}|\d{8})$', '', candidate)
    for text in (candidate, base):
        if models.get(text):
            return text
        dashed = _swap_version_sep(text, '.', '-')
        if dashed != text and models.get(dashed):
            return dashed
        dotted = _swap_version_sep(text, '-', '.')
        if dotted != text and models.get(dotted):
            return dotted
    return None


def _modifier_candidates(raw):
    wrappers = _wrapper_candidates(raw)
    out = []
    def push(item):
        if item and item not in out:
            out.append(item)
    for candidate in wrappers:
        push(candidate)
    for candidate in wrappers:
        cur = re.sub(r'-(?:\d{4}-\d{2}-\d{2}|\d{8})$', '', candidate)
        push(cur)
        while True:
            head = _strip_compound_region(cur)
            if head is not None:
                if not head or head in _BARE_VENDORS:
                    break
                push(head)
                cur = head
                continue
            if '-' not in cur:
                break
            head, tail = cur.rsplit('-', 1)
            if (tail not in _TRAILING_MODIFIERS and not _is_date_tag(tail)) or not head or head in _BARE_VENDORS:
                break
            push(head)
            cur = head
    return out


def lookup_model_key(models, raw):
    for candidate in _modifier_candidates(raw):
        hit = _lookup_exact_or_variant(models, candidate)
        if hit:
            return hit
    return None


def _lookup_alias(aliases, candidate):
    base = re.sub(r'-(?:\d{4}-\d{2}-\d{2}|\d{8})$', '', candidate)
    for text in (candidate, base):
        target = aliases.get(text)
        if isinstance(target, str) and target:
            return target
        dashed = _swap_version_sep(text, '.', '-')
        if dashed != text and isinstance(aliases.get(dashed), str) and aliases[dashed]:
            return aliases[dashed]
        dotted = _swap_version_sep(text, '-', '.')
        if dotted != text and isinstance(aliases.get(dotted), str) and aliases[dotted]:
            return aliases[dotted]
    return None


def codex_cost(event):
    """API-equivalent estimate with ccusage's Codex rules; unknown models stay unpriced.
    Resolves codex-auto-review and aliases across wrapper/region-stripped candidates (PRICE-REGION-2)."""
    table = pricing('codex-pricing.json')
    raw = str(event.get('model') or '')
    aliases = table.get('aliases', {})
    models = table.get('models', {})
    def auto_review_target():
        # The reviewer bills as the newest model released by the request's (UTC) day; a request read live is today's.
        stamp = event.get('timestamp')
        day = (datetime.fromtimestamp(stamp, timezone.utc) if isinstance(stamp, (int, float)) else datetime.now(timezone.utc)).date().isoformat()
        return next((row['model'] for row in table.get('autoReviewFallbacks', []) if day >= row['releasedOn']), 'gpt-5')
    found = None
    for candidate in _modifier_candidates(raw):
        base = re.sub(r'-(?:\d{4}-\d{2}-\d{2}|\d{8})$', '', candidate)
        if base == 'codex-auto-review':
            fallback = auto_review_target()
            resolved = _lookup_alias(aliases, fallback) or fallback
            matched = lookup_model_key(models, resolved)
            if matched:
                found = (matched, resolved, base)
                break
            continue
        target = _lookup_alias(aliases, candidate)
        if target:
            matched = lookup_model_key(models, target)
            if matched:
                found = (matched, target, base)
                break
        matched = _lookup_exact_or_variant(models, candidate)
        if matched:
            found = (matched, base, base)
            break
    if not found:
        # Codex pointed at another provider's model (WorkBuddy's DeepSeek, as workbuddy/deepseek-v4.1-flash): the
        # shared table has its price. An OpenAI model the Codex table doesn't list stays unpriced.
        if normalize_model(raw).startswith(OPENAI_FAMILIES):
            return None
        shared = pricing('model-pricing.json').get('models', {})
        key = lookup_model_key(shared, raw)
        return priced(shared[key], event) if key and shared.get(key) else None
    matched, resolved, base = found
    price = models.get(matched)
    if not price:
        return None
    rate = table.get('multipliers', {}).get(event.get('tier') or 'standard', {})
    return priced(price, event, rate.get(matched, rate.get(resolved, rate.get(base, 1.0))))


def model_cost(event):
    """Other vendors' models (DeepSeek, GLM, Kimi, Gemini…) from the same ccusage snapshot.
    Used only when the client logged no cost; names it does not list stay unpriced."""
    raw = str(event.get('model') or '')
    models = pricing('model-pricing.json').get('models', {})
    matched = lookup_model_key(models, raw)
    if matched and models.get(matched):
        return priced(models[matched], event)
    norm = normalize_model(raw)
    if norm.startswith(OPENAI_FAMILIES):
        return codex_cost(event)
    return None


# Names that are OpenAI's (and Codex's own reviewer): priced from the Codex table.
OPENAI_FAMILIES = ('gpt-', 'o1', 'o3', 'o4', 'codex-')


def identity(*values):
    return hashlib.sha256(json.dumps(values, sort_keys=True).encode()).hexdigest()


def metrics(model, inputs, output, cached=0, writes=0, cost=None):
    return {'model': str(model or '未知模型'), 'input': number(inputs), 'output': number(output),
            'cached': number(cached), 'writes': number(writes),
            'cost': number(cost) if isinstance(cost, (int, float)) and math.isfinite(cost) and cost >= 0 else None}


def project_name(path):
    """A project's name from its working directory (see swiftbar_projects); only the name is kept, never the path.
    A file:// address (the ChatGPT app writes some) is read as the path it stands for, %20 as a space."""
    if not isinstance(path, str) or not path.strip():
        return None
    path = path.strip()
    if path.startswith('file://'):path = unquote(path[7:])
    return swiftbar_projects.name_of(path)


# A ChatGPT app chat with no project folder runs in a folder the app makes for it, Documents/Codex/<day>/<slug>, named
# after the first words typed ("wo-d", "https-github-com-…"). Its requests keep the chat they belong to (a Guardian
# review its parent chat) and take the chat's title when a range is read; ChatGPT 对话 until it has one.
# A ChatGPT project's own folder, .chatgpt-projects/g-p-<id>, is named by its ID; the project's name comes from the app.
CHAT_MARK = '\x01'
CHAT_FOLDER = re.compile(r'/Codex/\d{4}-\d{2}-\d{2}/[^/]+/?$')
PROJECT_FOLDER = re.compile(r'/\.chatgpt-projects/(g-p-[0-9a-f]+)/?$')


def codex_project(data, session):
    cwd = data.get('cwd')
    if isinstance(cwd, str):
        path = cwd.strip().replace('\\', '/')
        if CHAT_FOLDER.search(path):return CHAT_MARK + str(data.get('parent_thread_id') or session)
        found = PROJECT_FOLDER.search(path)
        if found:return CHAT_MARK + found.group(1)
    return project_name(cwd)


def codex_names(root):
    """Chat titles by thread ID, and ChatGPT projects' names by project ID from the app's own state (only those)."""
    names = swiftbar_sessions.codex_titles(root)
    try:
        with open(Path(root) / '.codex-global-state.json', 'rb') as handle:projects = json.load(handle).get('local-projects')
    except (OSError, ValueError, AttributeError):projects = None
    for key, project in (projects or {}).items() if isinstance(projects, dict) else ():
        if isinstance(key, str) and isinstance(project, dict) and isinstance(project.get('name'), str) and project['name'].strip():
            names.setdefault(key, project['name'].strip())
    return names


def chat_projects(events, names):
    for event in events:
        project = event.get('project')
        if isinstance(project, str) and project.startswith(CHAT_MARK):
            key = project[1:]
            event = dict(event, project=names.get(key) or ('ChatGPT 项目' if key.startswith('g-p-') else 'ChatGPT 对话'))
        yield event


def codex_event(row, state):
    kind = row.get('type'); data = row.get('payload') or {}
    if kind == 'event_msg' and data.get('type') == 'thread_settings_applied':
        # A settings event without a tier says nothing; an unknown tier must not inherit the old one.
        settings = data.get('thread_settings')
        if isinstance(settings, dict) and 'reasoning_effort' in settings:
            state['effort'] = reasoning_effort(settings['reasoning_effort'])
        tier = (data.get('thread_settings') or {}).get('service_tier') if isinstance(data.get('thread_settings'), dict) else None
        if tier is not None:
            state['tier'] = SERVICE_TIERS.get(str(tier))
        return None
    if kind == 'session_meta':
        session = str(data.get('id') or data.get('session_id') or state['session'])
        state.update(session=session, provider=str(data.get('model_provider') or ''), project=codex_project(data, session))
    elif kind == 'turn_context':
        state['model'] = str(data.get('model') or state.get('model') or '未知模型')
        state['effort'] = reasoning_effort(data.get('effort'))
    elif kind == 'event_msg' and data.get('type') == 'token_count':
        info = data.get('info') or {}; total = info.get('total_token_usage') or {}
        last = info.get('last_token_usage') or {}
        if not total and not last:
            return None
        previous = state.get('total')
        if total:state['total'] = total
        if total and previous == total:
            return None
        fields = ['input_tokens', 'cached_input_tokens', 'output_tokens', 'total_tokens']
        # A recorded request delta avoids charging inherited cumulative counters.
        # ccusage prefers a recorded request delta; cumulative totals are a fallback.
        # Their jump can include inherited/compacted context, not just this request.
        values = last or {key:max(0,number(total.get(key))-number((previous or {}).get(key))) for key in fields}
        inputs = number(values.get('input_tokens')); cached = min(inputs, number(values.get('cached_input_tokens')))
        result = metrics(state.get('model'), inputs - cached, values.get('output_tokens'), cached)
        if inputs + result['output'] <= 0:
            return None
        if state.get('effort'):result['effort'] = state['effort']
        result.update(id=identity('codex', state['session'], total or [row['timestamp'],last]), session=identity(state['session']),
                      timestamp=stamp(row['timestamp']), provider=state.get('provider', ''), tier=state.get('tier'), project=state.get('project'))
        return result
    return None


def deepseek_event(row, state):
    kind = row.get('type'); data = row.get('data') or {}
    if kind == 'session':
        version = int(row.get('version', 0))
        if version not in (2, 3, 4):
            raise ValueError('不支持的日志版本')
        state.update(session=str(row.get('id') or state['session']), isSeeded=bool(row.get('isSeeded')), seeded=bool(row.get('isSeeded')),
                     seedLength=int(row.get('seedLength', 0)))
    elif kind == 'session/end-seed' and data.get('inherited'):
        state['seeded'] = False
    elif kind == 'request/header':
        header = data.get('header') or {}; config = header.get('config') or header
        state['model'] = config.get('model', state.get('model'))
        state['provider'] = config.get('provider', state.get('provider', ''))
    elif kind == 'llm/retry-started':
        state['attempt'] = int(state.get('attempt', 0)) + 1
    elif kind in ('assistant/message', 'assistant/attempt'):
        if state.get('seeded') or number(row.get('seq')) < state.get('seedLength', 0):
            return None
        usage = data.get('usage') if kind == 'assistant/message' else None
        if usage is None:
            for chunk in data.get('stream') or []:
                chunk = chunk.get('chunk', chunk) if isinstance(chunk, dict) else {}
                if chunk.get('type') == 'usage':
                    usage = chunk.get('usage')
        if not isinstance(usage, dict):
            return None
        message = data.get('message') or {}
        result = metrics(message.get('model') or state.get('model'), usage.get('inputTokens'),
                         usage.get('outputTokens'), usage.get('cacheReadTokens'), usage.get('cacheWriteTokens'))
        result.update(id=identity('dsh', state['session'], data.get('turn'), data.get('step'), state.get('attempt', 0)),
                      session=identity(state['session']), timestamp=stamp(row['time']),
                      provider=message.get('provider') or state.get('provider', ''))
        return result
    return None


def dsh_sessions_root(home):
    explicit = os.environ.get('DSH_SESSIONS_DIR', '').strip()
    if explicit:
        return Path(os.path.expanduser(explicit))
    configured = os.environ.get('DSH_HOME', '').strip()
    root = Path(os.path.expanduser(configured)) if configured else Path(home)/'.dsh'
    return root/'sessions'


def magpie_root(home):
    configured = os.environ.get('MAGPIE_USAGE_DIR')
    if configured:
        return Path(configured).expanduser()
    xdg = Path(os.environ.get('XDG_CONFIG_HOME') or '')
    return (xdg if xdg.is_absolute() else Path(home)/'.config')/'magpie'


def magpie_event(row, state):
    """Read counters from Magpie's log as Magpie totals them: its gateway's own calls and the calls a client
    reported to it (source 'reported': made straight to the vendor, which Magpie counts too, such as Cursor's),
    but not its internal probes or refused and handed-on calls."""
    source = row.get('source')
    if (source and source != 'reported') or row.get('rejected') or row.get('handed_on'):
        return None
    if not row.get('provider') or not row.get('model'):
        return None
    # A request the upstream refused before replying produced no usage to count.
    if number(row.get('status')) >= 400 and not number(row.get('out')):
        return None
    # Magpie already splits fresh input, cache reads and writes, and reports
    # reasoning within output. Price the actual model, not a routing group.
    model = row.get('served') or row['model']
    event = metrics(model, row.get('in'), row.get('out'), row.get('cache_read'), row.get('cache_write'), row.get('cost'))
    timestamp = stamp(row['t'])
    # The tier the upstream reported, else the one Magpie asked for: the local client prices by its request too.
    tier = row.get('tier_served') or row.get('tier_sent')
    # Offsets uniquely identify distinct requests even when a gateway reuses route IDs.
    event.update(id=identity('magpie', state['offset']), timestamp=timestamp, agent=str(row.get('agent') or ''), reported=source == 'reported',
                 session=identity(row['session']) if row.get('session') else None,
                 write1h=min(event['writes'],number(row.get('cache_write_1h'))),
                 cacheKnown=not row.get('cache_unknown'),
                 tier=SERVICE_TIERS.get(tier), fast=tier=='fast')
    if effort := reasoning_effort(row.get('effort')):event['effort'] = effort
    event.update(requestedModel=str(row['model']), provider=str(row['provider']))
    for key, names in (('account', ('account', 'account_name')), ('protocol', ('protocol', 'wire', 'api')), ('auth', ('auth', 'auth_type'))):
        val = next((str(row[n]).strip() for n in names if isinstance(row.get(n), str) and str(row[n]).strip()), None)
        if val: event[key] = val
    ms = number(row.get('ms'))
    if ms > 0: event['ms'] = ms
    ttft = row.get('ttft_ms') if row.get('ttft_ms') is not None else row.get('first_text_ms')
    if isinstance(ttft, (int, float)) and not isinstance(ttft, bool) and ttft >= 0: event['ttftMs'] = float(ttft)
    status = number(row.get('status'))
    if 100 <= status < 600: event['status'] = int(status)
    return event


def _jsonl_files(root, source):
    if source == 'magpie':
        log = root/'usage.jsonl'
        return [log] if log.is_file() else []
    if source == 'codex':
        roots = [root/name for name in ('sessions', 'archived_sessions') if (root/name).is_dir()]
        chosen={}
        # Active copy wins over archive; plain copy wins over compressed in each root.
        for folder in roots or [root]:
            for path in sorted(folder.rglob('*.jsonl*')):
                if not path.name.endswith(('.jsonl','.jsonl.zst')):continue
                relative=str(path.relative_to(folder)).removesuffix('.zst')
                chosen.setdefault(relative,path)
        return list(chosen.values())
    if source == 'qoder':
        # Main transcripts sort before their subagents/ folder, so a main copy is indexed first.
        return sorted((root/'projects' if (root/'projects').is_dir() else root).rglob('*.jsonl'))
    if source == 'workbuddy':
        roots = [root/name/'projects' for name in ('.workbuddy-ai','.workbuddy') if (root/name/'projects').is_dir()]
        if not roots and root==Path.home():return []
        if not roots: roots = [root/'projects' if (root/'projects').is_dir() else root]
        return sorted({path for folder in roots for path in folder.rglob('*.jsonl')})
    # Only one physical generation of each DSH session is authoritative.
    chosen = {}
    for path in root.rglob('session*.jsonl*'):
        match = re.fullmatch(r'session(?:\.v(\d+))?\.jsonl(?:\.zstd)?', path.name)
        if match:
            generation = int(match.group(1) or 0)
            if path.parent not in chosen or generation > chosen[path.parent][0]:
                chosen[path.parent] = (generation, path)
    return [value[1] for value in chosen.values()]


@lru_cache(maxsize=1)
def zstd_codec():
    try:
        from compression import zstd
    except ImportError:
        activate_vendor()
        try:
            from backports import zstd
        except ImportError:
            try:import zstandard as zstd
            except ImportError:return None
    return zstd


def _stream(path):
    if path.suffix not in ('.zstd','.zst'):
        return path.open('rb'), None, None
    if codec:=zstd_codec():
        stream=codec.ZstdFile(path,'rb') if hasattr(codec,'ZstdFile') else codec.open(path,'rb')
        return stream,None,None
    binary = shutil.which('zstd')
    if binary:
        command = [binary, '-dc', '--', str(path)]
    elif shutil.which('node'):
        command = [shutil.which('node'), '-e', "require('fs').createReadStream(process.argv[1]).pipe(require('zlib').createZstdDecompress()).pipe(process.stdout)", str(path)]
    else:
        raise RuntimeError('读取压缩日志需要 zstd 或支持 Zstandard 的 Node.js')
    process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, **quiet_subprocess())
    timer = threading.Timer(30, process.kill); timer.daemon = True; timer.start()
    return process.stdout, process, timer


# A source's index version rises when what its events hold changes, so old indexes are rebuilt.
# Codex and Qoder CN went to 5 when their events learned the project they ran in.
INDEX_VERSIONS = {'magpie': 8, 'codex': 7, 'qoder': 6}


def jsonl_usage(source, root, cache, start, end, zone, exclude_proxy=False, carriers=None, price=None, archive=None):
    """carriers: gateways that may have logged the same requests, with what they logged (see aggregate);
    without OpenCodex's own log, the plugin can only tell its sessions by their provider name.
    archive: where the events of log files that disappear are kept and read back (swiftbar_archive), or None."""
    root = Path(root).expanduser()
    if not root.is_dir():
        return {'error': '未找到记录目录'}
    db = Path(cache) / ('harness-v' + str(INDEX_VERSIONS.get(source, 4)) + '-' + source + '-' + identity(str(root.resolve()))[:12] + '.sqlite3')
    db.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    conn = sqlite3.connect(db, timeout=10); os.chmod(db, 0o600)
    try:
        # Every copy of an event is kept per file and deduplicated when read, so a
        # vanished file (archive or compression move) only drops its own rows.
        conn.executescript('CREATE TABLE IF NOT EXISTS files(path TEXT PRIMARY KEY, inode INTEGER, size INTEGER, mtime INTEGER, offset INTEGER, state TEXT); CREATE TABLE IF NOT EXISTS events(id TEXT, file TEXT, ts REAL, data TEXT, PRIMARY KEY(id, file)); CREATE INDEX IF NOT EXISTS events_ts ON events(ts); CREATE INDEX IF NOT EXISTS events_file ON events(file);')
        parser = {'codex':codex_event,'deepseek-harness':deepseek_event,'workbuddy':workbuddy_event,'qoder':qoder_event,'magpie':magpie_event}[source]
        errors = 0
        paths = _jsonl_files(root, source)
        read_errors = (OSError, EOFError, ValueError, RuntimeError, subprocess.SubprocessError)
        if any(path.suffix in ('.zst','.zstd') for path in paths) and (codec:=zstd_codec()):
            read_errors += (codec.ZstdError,)
        forget_missing(conn, {identity(str(path)) for path in paths}, archive)
        for path in paths:
            try:
                st = path.stat(); file_key = identity(str(path))
                previous = conn.execute('SELECT inode,size,mtime,offset,state FROM files WHERE path=?', (file_key,)).fetchone()
                if previous and previous[:3] == (st.st_ino, st.st_size, st.st_mtime_ns):
                    continue
                incremental = previous and previous[0] == st.st_ino and previous[1] < st.st_size and path.suffix not in ('.zstd','.zst')
                state = json.loads(previous[4]) if incremental else {'session': path.name.removesuffix('.zst').removesuffix('.jsonl')}
                offset = previous[3] if incremental else 0
                # Qoder CN files a conversation under its project's folder, as Claude does.
                folder = swiftbar_projects.transcript_project(path) if source == 'qoder' else None
                stream, process, timer = _stream(path)
                conn.execute('SAVEPOINT source_file')
                try:
                    if not incremental:
                        conn.execute('DELETE FROM events WHERE file=?', (file_key,))
                    if offset:
                        stream.seek(offset)
                    while True:
                        line = stream.readline(32 * 1024 * 1024)
                        if not line or not line.endswith(b'\n'):
                            break  # Never checkpoint an incomplete tail.
                        offset += len(line)
                        # Avoid parsing full tool/message content unless it carries usage or metadata.
                        if source == 'codex' and not any(key in line for key in (b'"token_count"', b'"session_meta"', b'"turn_context"', b'"thread_settings_applied"')):
                            continue
                        try:
                            row = json.loads(line)
                            if not isinstance(row, dict):
                                continue
                            if source != 'codex' and state.get('isSeeded') and row.get('type')=='session/end-seed' and (row.get('data') or {}).get('inherited'):
                                conn.execute('DELETE FROM events WHERE file=?', (file_key,))
                            event = parser(row, {'offset':offset} if source == 'magpie' else state)
                            if event and folder:
                                event['project'] = folder
                            if event:
                                conn.execute('INSERT OR REPLACE INTO events VALUES (?,?,?,?)', (event['id'], file_key, event['timestamp'], json.dumps(event)))
                        except (KeyError, TypeError, AttributeError, json.JSONDecodeError):
                            continue
                    if process and process.wait(timeout=2) != 0:
                        raise RuntimeError('压缩日志读取失败')
                    conn.execute('INSERT OR REPLACE INTO files VALUES (?,?,?,?,?,?)', (file_key, st.st_ino, st.st_size, st.st_mtime_ns, offset, json.dumps(state)))
                    conn.execute('RELEASE source_file')
                except Exception:
                    conn.execute('ROLLBACK TO source_file'); conn.execute('RELEASE source_file'); raise
                finally:
                    stream.close()
                    if timer: timer.cancel()
                    if process and process.poll() is None: process.kill(); process.wait()
            except read_errors:
                errors += 1
        conn.commit()
        events = kept.merged(conn, unique_events(conn, start, end), archive, start, end)
        if source == 'codex':events = chat_projects(events, codex_names(root))
        result = aggregate(events, start, end, zone, exclude_proxy, price or (codex_cost if source == 'codex' else model_cost), carriers)
        if errors:
            result['warning'] = '部分记录无法读取'
            result['partial'] = True
            if not result['summary']['requests']: result['error'] = '记录格式或权限待检查'
        if not paths and not (archive and Path(archive).is_file()):
            return {'error': '暂无用量记录'}
        return result
    except BaseException:
        # Python 3.11+ no longer resets open cursors on close; never leave the write lock behind.
        conn.rollback(); raise
    finally:
        conn.close()


# A local record and a gateway's record of one request usually finish within seconds of each other;
# Codex's auto-review writes its record a few minutes late. The exact token split is what identifies the call.
MATCH_WINDOW = 600


def gateway_row(kind, row, offset):
    """One request a gateway logged, as (id, agent, finish time, input incl. cache reads, cache reads, cache writes, output)."""
    if kind == 'magpie':
        event = magpie_event(row, {'offset': offset})
        if not event or event['input'] + event['cached'] + event['writes'] + event['output'] <= 0:return None
        return (event['id'], str(row.get('agent') or ''), event['timestamp'] + number(row.get('ms')) / 1000,
                event['input'] + event['cached'], event['cached'], event['writes'], event['output'])
    usage = row.get('usage')
    if not isinstance(usage, dict):return None
    return (identity(row.get('requestId') or offset), '', (number(row['timestamp']) + number(row.get('durationMs'))) / 1000,
            number(usage.get('inputTokens')), number(usage.get('cachedInputTokens')), number(usage.get('cacheCreationInputTokens')),
            number(usage.get('outputTokens')))


def gateway_requests(path, cache, start, end, kind='opencodex'):
    """The requests a gateway (OpenCodex or Magpie) logged around start..end, as client -> token split ->
    finish times; the client is '' when the gateway doesn't name it. Its log is appended to; when it is
    rewritten (new file, shorter, or another first line) the index starts over, so requests it no longer
    reports are not held against the local records either. Only these counters are kept, never request content."""
    path = Path(path); st = path.stat()
    with path.open('rb') as handle:head = identity(handle.readline(4096).decode('utf-8', 'replace'))
    db = Path(cache) / ('harness-gateway-v2-' + kind + '-' + identity(str(path.resolve()))[:12] + '.sqlite3')
    db.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    conn = sqlite3.connect(db, timeout=10); os.chmod(db, 0o600)
    try:
        conn.executescript('CREATE TABLE IF NOT EXISTS log(id INTEGER PRIMARY KEY CHECK(id=1), inode INTEGER, head TEXT, offset INTEGER); CREATE TABLE IF NOT EXISTS requests(id TEXT PRIMARY KEY, agent TEXT, ts REAL, input INTEGER, cached INTEGER, writes INTEGER, output INTEGER); CREATE INDEX IF NOT EXISTS requests_ts ON requests(ts);')
        known = conn.execute('SELECT inode,head,offset FROM log').fetchone()
        offset = known[2] if known and known[:2] == (st.st_ino, head) and known[2] <= st.st_size else 0
        if not offset:conn.execute('DELETE FROM requests')
        with path.open('rb') as handle:
            handle.seek(offset)
            while True:
                line = handle.readline(32 * 1024 * 1024)
                if not line or not line.endswith(b'\n'):break  # Never checkpoint an incomplete tail.
                offset += len(line)
                try:
                    row = json.loads(line)
                    request = gateway_row(kind, row, offset) if isinstance(row, dict) else None
                    if request:conn.execute('INSERT OR REPLACE INTO requests VALUES (?,?,?,?,?,?,?)', request[:3] + tuple(int(value) for value in request[3:]))
                except (KeyError, TypeError, AttributeError, ValueError):
                    continue
        conn.execute('INSERT OR REPLACE INTO log VALUES (1,?,?,?)', (st.st_ino, head, offset))
        conn.commit()
        clients = {}
        for agent, finished, *split in conn.execute('SELECT agent,ts,input,cached,writes,output FROM requests WHERE ts>=? AND ts<=?', (start - MATCH_WINDOW, end + MATCH_WINDOW)):
            clients.setdefault(agent, {}).setdefault(tuple(split), []).append(finished)
        return clients
    except BaseException:
        conn.rollback(); raise
    finally:
        conn.close()


def requests_from(clients, agents=None):
    """A fresh copy of the requests these clients sent (all of them when agents is None): matching uses them up."""
    carried = {}
    for agent, requests in clients.items():
        if agents is None or agent in agents:
            for split, times in requests.items():carried.setdefault(split, []).extend(times)
    return carried


def carried_by(carried, event):
    """Whether a gateway logged this very request: the same token split, finished within MATCH_WINDOW.
    Each logged request accounts for one local record only."""
    inputs, cached, writes, output = (int(number(event.get(k))) for k in ('input', 'cached', 'writes', 'output'))
    # Gateways report input with cache reads, and some with cache writes as well.
    times = carried.get((inputs + cached, cached, writes, output)) or (writes and carried.get((inputs + cached + writes, cached, writes, output)))
    if not times:return False
    nearest = min(times, key=lambda t:abs(t - event['timestamp']))
    if abs(nearest - event['timestamp']) > MATCH_WINDOW:return False
    times.remove(nearest)
    return True


def split_carried(events, carriers, exclude_proxy=False, view=lambda event:event):
    """The events no gateway carried, and those each gateway did. carriers: (name, its requests);
    requests are None when that gateway's log can't be read here, so nothing is matched against it."""
    counted = []; carried = {}
    for event in events:
        seen = view(event)
        if exclude_proxy and str(seen.get('provider', '')).lower() in ('opencodex', 'ocx'):
            by = 'OpenCodex'
        else:
            by = next((name for name, requests in carriers if requests and carried_by(requests, seen)), None)
        if by:carried.setdefault(by, []).append(event)
        else:counted.append(event)
    return counted, carried


def summary_parts(counted, carried, tally):
    """Summary's share of a source, plus each gateway's share, which Summary adds back when that
    gateway has nothing to show (its card can't count those requests then)."""
    def part(events):
        result = tally(events)
        return {key:result[key] for key in ('summary', 'models', 'days', 'hours', 'firstActivityAt')}
    return {'counted':part(counted), 'carried':{name:len(events) for name, events in carried.items()},
            'carriedParts':{name:part(events) for name, events in carried.items()}}


def forget_missing(conn, active, archive=None):
    """Drop what the index holds for files that are gone; with an archive, their events move there first."""
    for (key,) in conn.execute('SELECT path FROM files').fetchall():
        if key not in active:
            if archive:kept.keep(archive, conn.execute('SELECT id,ts,data FROM events WHERE file=?', (key,)).fetchall())
            conn.execute('DELETE FROM events WHERE file=?', (key,)); conn.execute('DELETE FROM files WHERE path=?', (key,))


def unique_events(conn, start, end):
    """One copy per event ID, whichever file was indexed first."""
    rows = conn.execute('SELECT data FROM events WHERE rowid IN (SELECT MIN(rowid) FROM events GROUP BY id) AND ts>=? AND ts<=?', (start, end))
    return (json.loads(row[0]) for row in rows)


def best_timed_events(conn, start, end):
    """One copy per event ID, the one whose time is the most exact (its 'timing'), else whichever was indexed first: a
    generation kept by both Antigravity's app and its IDE can be dated by its own step in one and only by when its
    conversation began in the other (AGY-1). The copy is chosen first, then the range: the day is the exact one's."""
    rows = conn.execute("SELECT data FROM events WHERE rowid IN (SELECT r FROM (SELECT rowid AS r, ROW_NUMBER() OVER (PARTITION BY id ORDER BY "
                        "COALESCE(json_extract(data,'$.timing'),0) DESC, rowid) AS n FROM events) WHERE n=1) AND ts>=? AND ts<=?", (start, end))
    return (json.loads(row[0]) for row in rows)


def aggregate(events, start, end, zone, exclude_proxy=False, price=None, carriers=None):
    """A source's own card covers all its records. When a gateway (OpenCodex, Magpie) logged some of
    the same requests, 'counted' holds only the rest, which is what Summary adds for this source."""
    events = [event for event in events if start <= event['timestamp'] <= end
              and (sum(number(event.get(k)) for k in ('input', 'output', 'cached', 'writes')) > 0 or number(event.get('credits')) > 0)]
    result = tally(events, zone, price)
    if exclude_proxy or carriers:
        result.update(summary_parts(*split_carried(events, carriers or [], exclude_proxy), lambda rows:tally(rows, zone, price)))
    result['proxyMatched'] = dict(carriers or []).get('OpenCodex') is not None
    return result


def tally(events, zone, price=None):
    def empty():
        return dict(totalTokens=0, inputTokens=0, outputTokens=0, cachedInputTokens=0,
                    requests=0, estimatedCostUsd=0, unpricedRequests=0, credits=0)
    summary = empty(); models = {}; projects = {}; days = {}; hours = {}; sessions = set(); first = None; clients = {}
    for event in events:
        ts = event['timestamp']
        i, o, r, w = [number(event.get(k)) for k in ('input', 'output', 'cached', 'writes')]
        credits = number(event.get('credits'))
        cost = event.get('cost')
        if cost is None and price: cost = price(event)
        # A gateway names the client that sent each request (Magpie's agent).
        if 'agent' in event:
            client = clients.setdefault(event['agent'], {'totalTokens': 0, 'requests': 0})
            client['totalTokens'] += i + o + r + w; client['requests'] += 1
        first = ts if first is None else min(first, ts)
        day = datetime.fromtimestamp(ts, zone).date().isoformat()
        if event.get('session') is not None:sessions.add(event['session'])
        for target in [summary, models.setdefault(event['model'], empty()), projects.setdefault(event.get('project') or '', empty()), days.setdefault(day, empty()), hours.setdefault(int(ts//3600)*3600, empty())]:
            target['totalTokens'] += i + o + r + w; target['inputTokens'] += i + r + w
            target['outputTokens'] += o; target['cachedInputTokens'] += r; target['requests'] += 1; target['credits'] += credits
            if 'cacheKnown' in event:
                target['cacheEligibleInputTokens'] = target.get('cacheEligibleInputTokens',0) + (i+r+w if event['cacheKnown'] else 0)
            if cost is None: target['unpricedRequests'] += 1
            else: target['estimatedCostUsd'] += cost
    summary['sessions'] = len(sessions)
    summary['coverageRatio'] = (summary['requests'] - summary['unpricedRequests']) / max(1, summary['requests'])
    result = {'summary': summary, 'models': [dict(v, model=k) for k,v in models.items()], 'projects': [dict(v, project=k) for k,v in projects.items()],
              'days': [dict(v, date=k) for k,v in sorted(days.items())],
              'hours': [dict(v, timestamp=k) for k,v in sorted(hours.items())],
              'firstActivityAt': first}
    if clients:result['clients'] = [dict(v, agent=k) for k,v in clients.items()]
    return result


def opencode_usage(root, start, end, zone, exclude_proxy=False, carriers=None):
    root = Path(root).expanduser(); database = root if root.is_file() else root/'opencode.db'
    if not database.is_file(): return {'error': '未找到 OpenCode 数据库'}
    conn = sqlite3.connect(database.resolve().as_uri()+'?mode=ro', uri=True, timeout=4)
    try:
        conn.execute('PRAGMA query_only=ON')
        rows = conn.execute("SELECT id,session_id,time_created,data FROM message WHERE time_created>=? AND time_created<=? AND json_extract(data,'$.role')='assistant'", (int(start*1000), int(end*1000)))
        def events():
            for key, session, created, raw in rows:
                try:
                    data = json.loads(raw); usage = data.get('tokens') or {}; cached = usage.get('cache') or {}
                    event = metrics(data.get('modelID'), usage.get('input'), usage.get('output'), cached.get('read'), cached.get('write'), data.get('cost'))
                    folder = data.get('path') if isinstance(data.get('path'), dict) else {}
                    event.update(id=identity(key), session=identity(session), timestamp=created/1000, provider=data.get('providerID',''),
                                 project=project_name(folder.get('cwd') or folder.get('root')))
                    yield event
                except (ValueError, TypeError, AttributeError): continue
        return aggregate(events(), start, end, zone, exclude_proxy, model_cost, carriers)
    finally:
        conn.close()


def chatgpt_account(binary=None, home=None):
    """Use official read-only App Server methods; never refresh/login or invoke a model."""
    binary = binary or shutil.which('codex')
    if not binary: return {'state': '未安装 ChatGPT 编程客户端', 'windows': []}
    environment = os.environ.copy()
    if home: environment['CODEX_HOME'] = str(home)
    try:
        process = subprocess.Popen(cli_args(binary,'app-server'), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                   stderr=subprocess.DEVNULL, env=environment, **quiet_subprocess())
    except (OSError,ValueError):
        return {'error':'无法启动 ChatGPT 编程客户端'}
    # On Windows select() accepts sockets only. Read complete frames on a pipe
    # thread; the caller still has one deadline for the whole handshake.
    incoming=queue.Queue(maxsize=32);stop=threading.Event()
    def read_frames():
        try:
            while not stop.is_set():
                raw=process.stdout.readline(1024*1024+1)
                if len(raw)>1024*1024:raw=b''
                while not stop.is_set():
                    try:incoming.put(raw,timeout=.1);break
                    except queue.Full:continue
                if not raw:break
        except (OSError,ValueError):pass
    reader=threading.Thread(target=read_frames,daemon=True);reader.start()
    sequence=0;deadline=time.monotonic()+12
    def send(value):
        process.stdin.write((json.dumps(value)+'\n').encode()); process.stdin.flush()
    def call(method, params=None):
        nonlocal sequence
        sequence+=1;request_id=sequence
        send({'id':request_id,'method':method,'params':params or {}})
        while time.monotonic()<deadline:
            try:line=incoming.get(timeout=max(0,deadline-time.monotonic()))
            except queue.Empty:break
            if not line:break
            try:response=json.loads(line)
            except ValueError:continue
            if isinstance(response,dict) and response.get('id')==request_id:return response.get('result')
        return None
    try:
        if call('initialize', {'clientInfo': {'name':'starmeter','title':'Starmeter','version':'5.0.0'}}) is None:
            return {'error':'客户端接口不可用'}
        send({'method':'initialized'})
        account = call('account/read', {'refreshToken':False})
        if not isinstance(account,dict):return {'error':'无法读取客户端登录状态'}
        if (account.get('account') or {}).get('type') not in ('chatgpt', 'chatgptAuthTokens'):
            return {'state':'需 ChatGPT 账户登录','windows':[]}
        result = call('account/rateLimits/read')
        if not isinstance(result,dict):return {'error':'额度暂不可用'}
        buckets = result.get('rateLimitsByLimitId') or {}
        if not buckets and result.get('rateLimits'): buckets = {'codex': result['rateLimits']}
        windows = []
        for key,bucket in buckets.items():
            if not isinstance(bucket,dict): continue
            for slot in ('primary','secondary'):
                window=bucket.get(slot)
                if not isinstance(window,dict) or not isinstance(window.get('usedPercent'),(int,float)): continue
                windows.append({'name':str(bucket.get('limitName') or key), 'slot':slot,
                                'remaining':max(0,min(100,100-window['usedPercent'])),
                                'minutes':number(window.get('windowDurationMins')), 'resetsAt':number(window.get('resetsAt'))})
        out = {'state':'已同步' if windows else '暂无可读取额度','windows':windows,
               'plan':str((account.get('account') or {}).get('planType') or '')}
        # Beside the windows (订阅额度框架): the Credits spent once they are used up, the free resets on offer, and
        # whether ordinary use has stopped.
        snapshot = result.get('rateLimits') or next(iter(buckets.values()), None)
        credits = snapshot.get('credits') if isinstance(snapshot, dict) else None
        if isinstance(credits, dict) and (credits.get('unlimited') is True or credits.get('hasCredits') is True):
            balance = credits.get('balance')
            try:balance = float(balance.strip()) if isinstance(balance, str) else float(balance) if isinstance(balance, (int, float)) and not isinstance(balance, bool) else None
            except ValueError:balance = None
            out['credits'] = {'balance': balance, 'unlimited': credits.get('unlimited') is True}
        offered = [credit.get('expiresAt') for credit in ((result.get('rateLimitResetCredits') or {}).get('credits') or [])
                   if isinstance(credit, dict) and credit.get('status') == 'available']
        if offered:
            soonest = min((float(at) for at in offered if isinstance(at, (int, float)) and not isinstance(at, bool)), default=None)
            out['resets'] = {'count': len(offered), 'expiresAt': soonest}
        if result.get('ordinaryUsageAllowed') is False:out['blocked'] = True
        return out
    except (OSError, ValueError, subprocess.SubprocessError):
        return {'error':'额度暂不可用'}
    finally:
        stop.set()
        if process.poll() is None: process.terminate()
        try: process.wait(timeout=2)
        except subprocess.TimeoutExpired: process.kill(); process.wait()
        reader.join(timeout=2)
        process.stdin.close(); process.stdout.close()

def workbuddy_event(row, state):
    """WorkBuddy project transcripts, including tool calls with the same response ID."""
    if row.get('type') not in ('message', 'function_call', 'assistant'):
        return None
    message = row.get('message') or {}; provider = row.get('providerData') or {}
    if row.get('role', message.get('role')) not in (None, 'assistant'):
        return None
    usage = message.get('usage') or provider.get('usage') or {}
    if not isinstance(usage, dict) or not usage:
        return None
    inputs = number(usage.get('input_tokens'))
    cached = min(inputs, number(usage.get('cache_read_input_tokens')))
    # WorkBuddy normalizes inclusive prompt/output counters. Cache and reasoning
    # are already part of them; rawUsage.credit is not a USD cost.
    event = metrics(provider.get('model') or message.get('model'), inputs-cached,
                    usage.get('output_tokens'), cached)
    response = provider.get('messageId') or message.get('id') or row.get('id')
    if not response: return None
    event.update(id=identity('workbuddy', response), session=identity(row.get('sessionId') or state['session']),
                 timestamp=stamp(row['timestamp']), provider=provider.get('provider', ''))
    return event


def qoder_event(row, state):
    """Qoder CN transcripts (~/.qoder-cn/projects): Claude-style assistant rows. Plan-billed requests
    record Qoder Credits with every token count at zero; Credits are Qoder's own unit, never USD
    and never converted into tokens."""
    if row.get('type') != 'assistant':
        return None
    message = row.get('message') or {}; usage = message.get('usage')
    if not isinstance(usage, dict):
        return None
    credits = number(usage['credits']) if 'credits' in usage else number(usage.get('original_credits'))
    model = str(message.get('model') or '')
    # Bring-your-own-key models carry a qoder-custom-<id>/ prefix before the provider's model name.
    if model.startswith('qoder-custom-') and '/' in model:
        model = model.split('/', 1)[1]
    event = metrics(model, usage.get('input_tokens'), usage.get('output_tokens'),
                    usage.get('cache_read_input_tokens') or usage.get('cached_tokens'), usage.get('cache_creation_input_tokens'))
    if event['input'] + event['output'] + event['cached'] + event['writes'] <= 0 and credits <= 0:
        return None
    session = str(row.get('sessionId') or state['session']); response = message.get('id') or row.get('uuid')
    try: when = stamp(row.get('timestamp') or message.get('timestamp'))
    except (TypeError, ValueError): return None
    if not response:
        return None
    # A streamed reply is rewritten under the same message ID; the newest copy in a file wins.
    event.update(id=identity('qoder', session, response), session=identity(session), credits=credits, timestamp=when, project=project_name(row.get('cwd')))
    return event


def gemini_event(row, state):
    if row.get('sessionId'):
        state['session'] = str(row['sessionId'])
    if row.get('type') != 'gemini' or not isinstance(row.get('tokens'), dict) or not row.get('id'):
        return None
    usage = row['tokens']; inputs = number(usage.get('input')); cached = min(inputs, number(usage.get('cached')))
    # Gemini returns thoughts separately from candidate output. Prefer its
    # authoritative total so fields cannot accidentally count a token twice.
    output = number(usage.get('output')) + number(usage.get('thoughts'))
    total = number(usage.get('total')); tool = number(usage.get('tool'))
    if total >= inputs and total > 0:
        tool=min(tool,total-inputs)
        output=total-inputs-tool
    result = metrics(row.get('model'), inputs-cached+tool, output, cached)
    result.update(id=identity('gemini', row['id']), session=identity(state['session']),
                  timestamp=stamp(row['timestamp']), provider='google')
    return result


# Where Antigravity keeps its conversations under the Gemini root, a SQLite store each: the app's, the agy CLI's and
# the IDE's, with their implicit (background) ones. The older .pb files beside them can only be read through a running
# Antigravity and are left out.
ANTIGRAVITY_STORES = ('antigravity/conversations', 'antigravity-cli/conversations', 'antigravity-cli/conversations/implicit',
                      'antigravity-ide/conversations', 'antigravity-ide/conversations/implicit')


def antigravity_stores(root):
    """Antigravity's conversation stores under a Gemini root; an empty one (created, not yet written) is left alone."""
    found = []
    for folder in ANTIGRAVITY_STORES:
        try:entries = os.listdir(Path(root)/folder)
        except OSError:continue
        for name in entries:
            path = Path(root)/folder/name
            try:
                if name.endswith('.db') and path.is_file() and path.stat().st_size > 0:found.append(path)
            except OSError:pass
    return sorted(found)


def store_state(path):
    """A store's size and last change (ns), its write-ahead log's included: a conversation being written keeps its
    newest pages there."""
    st = path.stat()
    try:log = Path(str(path)+'-wal').stat(); return st.st_size+log.st_size, max(st.st_mtime_ns, log.st_mtime_ns)
    except OSError:return st.st_size, st.st_mtime_ns


def proto(data):
    """A protobuf message's fields by number, in order ([(number, int or bytes)]); None when the bytes aren't one.
    Antigravity's records have no schema to go by: the fields are read by the numbers its own records were seen to use."""
    fields, at = [], 0
    def varint():
        nonlocal at
        value = 0
        for shift in range(0, 64, 7):
            if at >= len(data):return None
            byte = data[at]; at += 1
            value |= (byte & 0x7f) << shift
            if byte < 0x80:return value & 0xffffffffffffffff
        return None
    def take(size):
        nonlocal at
        if size is None or at+size > len(data):return None
        part = data[at:at+size]; at += size
        return part
    while at < len(data):
        key = varint()
        if key is None or key >> 3 == 0:return None
        kind = key & 7
        if kind == 0:value = varint()
        elif kind == 1:part = take(8); value = None if part is None else int.from_bytes(part, 'little')
        elif kind == 5:part = take(4); value = None if part is None else int.from_bytes(part, 'little')
        elif kind == 2:value = take(varint())
        else:return None
        if value is None:return None
        fields.append((key >> 3, value))
    return fields


def proto_number(fields, number):
    return next((v for n, v in fields if n == number and isinstance(v, int)), None)


def proto_bytes(fields, number):
    return next((v for n, v in fields if n == number and isinstance(v, bytes)), None)


def proto_text(fields, number):
    """A field as text; empty text counts as none."""
    value = proto_bytes(fields, number)
    try:return value.decode() or None if value is not None else None
    except UnicodeDecodeError:return None


def proto_moment(data):
    """A timestamp message ({1: seconds, 2: nanoseconds}) as seconds; one before 1970 or from the year 3000 is none."""
    fields = proto(data) if data is not None else None
    if not fields or proto_number(fields, 1) is None:return None
    at = float(proto_number(fields, 1)) + (proto_number(fields, 2) or 0) / 1e9
    return at if 0 < at < 32503680000 else None


def antigravity_model(ident, *, with_effort=False):
    """The API model an Antigravity id names. Google writes its ids as the model and the thinking level chosen
    (claude-opus-5-5-medium, gemini-3.8-flash-high, gpt-oss-120b-medium), which no price table carries; an Orchestrator
    runs on the Gemini 4 model it is named for (its own catalog lists gemini-pro-orchestrator as Carbon's)."""
    ident = ident.lower()
    base, sep, level = ident.rpartition('-')
    base, effort = (base, level) if sep and level in ('low', 'medium', 'high', 'xhigh') else (ident, None)
    if base == 'gemini-pro-orchestrator':base = 'gemini-4-carbon'
    elif base.startswith('gemini-pro-orchestrator-'):base = 'gemini-4' + base[len('gemini-pro-orchestrator'):]
    return (base, effort) if with_effort else base


def display_model(name):
    """The model a generation's display name names when it has no id of its own, in the ids' own form: Gemini 4 Carbon
    (High) as gemini-4-carbon, Claude Opus 5.5 (Medium) as claude-opus-5-5, Orchestrator (Neon) as gemini-4-neon."""
    base, _, level = name.partition(' (')
    if base.strip() == 'Orchestrator':return 'gemini-4-' + level.rstrip(')').strip().lower()
    ident = '-'.join(base.strip().lower().split())
    return ident.replace('.', '-') if ident.startswith('claude-') else ident


def antigravity_project(path, conversation):
    """The project an Antigravity conversation ran in, by name: the first workspace its own list (conversation_summaries.db
    beside conversations/) gives it; none outside any project."""
    folder = next((p for p in Path(path).parents if p.name == 'conversations'), None)
    listing = folder.parent/'conversation_summaries.db' if folder is not None else None
    if listing is None or not listing.is_file():return None
    try:
        db = sqlite3.connect(listing.resolve().as_uri()+'?mode=ro', uri=True, timeout=2)
        try:row = db.execute('SELECT workspace_uris FROM conversation_summaries WHERE conversation_id=?', (conversation,)).fetchone()
        finally:db.close()
        uris = json.loads(row[0]) if row and isinstance(row[0], str) else None
    except (sqlite3.Error, ValueError):return None
    first = next((uri for uri in uris if isinstance(uri, str)), None) if isinstance(uris, list) else None
    return project_name(first) if first else None


def antigravity_projects(stores):
    """The project each of these Antigravity stores' conversations ran in, by its session (the identity of its id), as
    its list (conversation_summaries.db beside conversations/) says now: one query per list. Kept by both the app and
    the IDE, the first list that names one."""
    lists, found = {}, {}
    for path in stores:
        path = Path(path)
        folder = next((p for p in path.parents if p.name == 'conversations'), None)
        if folder is None:continue
        listing = folder.parent/'conversation_summaries.db'
        if listing not in lists:
            rows = {}
            if listing.is_file():
                try:
                    db = sqlite3.connect(listing.resolve().as_uri()+'?mode=ro', uri=True, timeout=2)
                    try:rows = {c: u for c, u in db.execute('SELECT conversation_id, workspace_uris FROM conversation_summaries') if isinstance(c, str) and isinstance(u, str)}
                    finally:db.close()
                except sqlite3.Error:rows = {}
            lists[listing] = rows
        uris = lists[listing].get(path.stem)
        try:listed = json.loads(uris) if uris is not None else None
        except ValueError:listed = None
        first = next((uri for uri in listed if isinstance(uri, str)), None) if isinstance(listed, list) else None
        session = identity(path.stem)
        if found.get(session) is None:found[session] = project_name(first) if first else None
    return found


def antigravity_file(path, changed):
    """One Antigravity conversation's requests, from its store's gen_metadata: a row each, with its tokens
    (exa.codeium_common_pb.ModelUsageStats: 2 input not from the cache, 3 output, which is 9 thinking and 10 the
    answer, 4 written to the cache, 5 read from it, 11 the response), its model (19, else its display name 21) and when
    its step began (the steps row copying its response, else the one of its generation, else when the conversation
    began, else the store's last change). A row whose output isn't its two parts was written to another layout and is
    left out rather than misread."""
    db = sqlite3.connect(path.resolve().as_uri()+'?mode=ro', uri=True, timeout=2)
    try:
        db.execute('PRAGMA query_only=ON')
        conversation = path.stem; by_response = {}; by_generation = {}; project = antigravity_project(path, conversation)
        for (metadata,) in db.execute('SELECT metadata FROM steps'):
            fields = proto(metadata) if isinstance(metadata, bytes) else None
            if fields is None:continue
            at = proto_moment(proto_bytes(fields, 1))
            if at is None:continue
            usage = proto(proto_bytes(fields, 9)) if proto_bytes(fields, 9) is not None else None
            for key, times in ((proto_text(usage, 11) if usage else None, by_response), (proto_text(fields, 12), by_generation)):
                if key:times[key] = min(times.get(key, at), at)
        began = None
        row = db.execute('SELECT data FROM trajectory_metadata_blob').fetchone()
        if row and isinstance(row[0], bytes):
            fields = proto(row[0])
            if fields:began = proto_moment(proto_bytes(fields, 2))
        events = []
        for idx, data in db.execute('SELECT idx, data FROM gen_metadata ORDER BY idx'):
            top = proto(data) if isinstance(data, bytes) else None
            generation = proto(proto_bytes(top, 1)) if top and proto_bytes(top, 1) is not None else None
            usage = proto(proto_bytes(generation, 4)) if generation and proto_bytes(generation, 4) is not None else None
            if usage is None:continue
            total, thinking, answer = proto_number(usage, 3), proto_number(usage, 9), proto_number(usage, 10)
            if thinking is None and answer is None:output = total or 0
            else:
                output = (thinking or 0) + (answer or 0)
                if total is not None and total != output:continue
            response = proto_text(usage, 11)
            # How exactly the time is known: 3 its response's step, 2 its generation's, 1 when the conversation began,
            # 0 the store's last change.
            at, timing = by_response.get(response) if response else None, 3
            if at is None:
                generation_id = proto_text(top, 4)
                at, timing = by_generation.get(generation_id) if generation_id else None, 2
            if at is None:at, timing = (began, 1) if began is not None else (changed, 0)
            name = proto_text(generation, 21)
            ident = proto_text(generation, 19)
            model, effort = antigravity_model(ident, with_effort=True) if ident else (display_model(name) if name else None, None)
            if not effort and name and name.endswith(')'):
                _, sep, level = name[:-1].rpartition(' (')
                level = level.strip().lower()
                if sep and level in ('none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra', 'auto', 'adaptive'):
                    effort = level
            event = metrics(model, proto_number(usage, 2) or 0, output, proto_number(usage, 5) or 0, proto_number(usage, 4) or 0)
            event.update(id=identity('antigravity', response or '%s:%d' % (conversation, idx or 0)), session=identity(conversation),
                         timestamp=at, provider='google', timing=timing)
            if effort:event['effort'] = effort
            if project:event['project'] = project
            events.append(event)
        return events
    finally:db.close()


def gemini_files(folder, root):
    """Gemini CLI's session files under a folder: session-*.json(l), and any JSONL in a chats folder (new subagents use
    UUID names). Looking through the root itself, Antigravity's own folders are left out (its stores are read apart; its
    config holds a node_modules)."""
    found = set()
    for here, folders, files in os.walk(folder):
        here = Path(here)
        if here == root:folders[:] = [name for name in folders if not (name.startswith('antigravity') or name == 'config')]
        parts = here.relative_to(folder).parts
        for name in files:
            path = here/name
            if name.startswith('session-') and '.json' in name and path.suffix in ('.json', '.jsonl'):found.add(path)
            if name.endswith('.jsonl') and 'chats' in parts:found.add(path)
    return found


def gemini_usage(root, cache, start, end, zone, exclude_proxy=False, carriers=None, archive=None, price=model_cost):
    """Gemini's usage on this computer: Gemini CLI's JSON and JSONL sessions (spent rewinds included) and Antigravity's
    conversations (the app's, the agy CLI's and the IDE's), all under the Gemini root."""
    root = Path(root).expanduser()
    if not root.is_dir(): return {'error':'未找到 Gemini 用量记录'}
    folders = [root/'tmp'] if (root/'tmp').is_dir() else [root]
    paths = sorted({p for folder in folders for p in gemini_files(folder, root)})
    stores = antigravity_stores(root)
    if not paths and not stores and not (archive and Path(archive).is_file()): return {'error':'暂无 Gemini 用量记录'}
    # v3: Antigravity's models are kept by the API model they name (antigravity_model); v4: each of its generations says
    # how exactly its time is known (AGY-1). Older readings are read again.
    target = Path(cache)/('harness-gemini-v6-'+identity(str(root.resolve()))[:12]+'.sqlite3')
    target.parent.mkdir(parents=True,exist_ok=True,mode=0o700)
    db = sqlite3.connect(target,timeout=10);os.chmod(target,0o600)
    try:
        db.executescript('CREATE TABLE IF NOT EXISTS files(path TEXT PRIMARY KEY,size INTEGER,mtime INTEGER); CREATE TABLE IF NOT EXISTS events(id TEXT,file TEXT,ts REAL,data TEXT,PRIMARY KEY(id,file)); CREATE INDEX IF NOT EXISTS events_ts ON events(ts); CREATE INDEX IF NOT EXISTS events_file ON events(file);')
        errors=0
        # Deleted sessions keep contributing only through the archive, when there is one.
        with db:forget_missing(db,{identity(str(path)) for path in paths+stores},archive)
        for path in paths:
            file_id=identity(str(path))
            # Gone since it was listed (a session deleted meanwhile): read short this time, not a failed read.
            try:st=path.stat()
            except OSError:errors+=1;continue
            if db.execute('SELECT size,mtime FROM files WHERE path=?',(file_id,)).fetchone()==(st.st_size,st.st_mtime_ns):continue
            if st.st_mtime<start:continue
            state={'session':path.stem};events=[]
            try:
                with path.open(encoding='utf-8') as handle:
                    if path.suffix=='.json':
                        data=json.load(handle);state['session']=str(data.get('sessionId') or state['session']);records=data.get('messages') or []
                    else:
                        def lines():
                            for line in handle:
                                if not line.endswith('\n'):break
                                try:yield json.loads(line)
                                except ValueError:continue
                        records=lines()
                    for row in records:
                        if not isinstance(row,dict):continue
                        if row.get('sessionId'):state['session']=str(row['sessionId'])
                        # Legacy full-history checkpoints and repeated message
                        # records share IDs. Rewinds don't refund spent tokens.
                        checkpoint=(row.get('$set') or {}).get('messages',[]) if isinstance(row.get('$set',{}),dict) else []
                        for item in [row]+checkpoint:
                            event=gemini_event(item,state)
                            if event:events.append(event)
                with db:
                    db.execute('DELETE FROM events WHERE file=?',(file_id,))
                    for e in events:db.execute('INSERT OR REPLACE INTO events VALUES (?,?,?,?)',(e['id'],file_id,e['timestamp'],json.dumps(e)))
                    db.execute('INSERT OR REPLACE INTO files VALUES (?,?,?)',(file_id,st.st_size,st.st_mtime_ns))
            # A session that isn't an object (AttributeError) is one unread file, as the engine counts it.
            except (OSError,ValueError,TypeError,KeyError,AttributeError):errors+=1
        # Antigravity's stores, each read again only when it or its write-ahead log changed. A generation kept in two
        # stores (the app's and the IDE's) counts once, by its response.
        for path in stores:
            file_id=identity(str(path))
            try:size,mtime=store_state(path)
            except OSError:errors+=1;continue
            if db.execute('SELECT size,mtime FROM files WHERE path=?',(file_id,)).fetchone()==(size,mtime):continue
            try:events=antigravity_file(path,mtime/1e9)
            except (OSError,sqlite3.Error):errors+=1;continue
            with db:
                db.execute('DELETE FROM events WHERE file=?',(file_id,))
                for e in events:db.execute('INSERT OR REPLACE INTO events VALUES (?,?,?,?)',(e['id'],file_id,e['timestamp'],json.dumps(e)))
                db.execute('INSERT OR REPLACE INTO files VALUES (?,?,?)',(file_id,size,mtime))
        # Antigravity serves Claude and GPT models too: each request is priced by the model it names (the plugin
        # passes magpie_price, as the engine does).
        events=kept.merged(db,best_timed_events(db,start,end),archive,start,end)
        # Each Antigravity conversation's project as its list says now: the index keeps the one read with the store, and
        # a list written after (a workspace added, changed or taken away) changes no store (AGY-5).
        projects=antigravity_projects(stores)
        for event in events:
            if 'timing' in event and event.get('session') in projects:
                if projects[event['session']]:event['project']=projects[event['session']]
                else:event.pop('project',None)
        result=aggregate(events,start,end,zone,exclude_proxy,price,carriers)
        if errors:
            result['partial']=True
            if not result['summary']['requests']:result['error']='Gemini 记录格式待检查'
        return result
    finally:db.close()
