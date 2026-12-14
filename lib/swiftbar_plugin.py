"""
Starmeter 的 SwiftBar 插件主体，由入口 starmeter.30s.sh 加载。

入口承担两种角色：
  1. 无参数运行      输出菜单（首行是菜单栏标题，之后是下拉菜单）
  2. --action <名称> 执行一个操作（重启、停止、同步、切换账号……）

OpenCodex 数据走本机管理接口；Claude 索引桌面 App 与各处 Claude Code 会话的本机用量。
OpenCodex 鉴权用 ~/.opencodex/admin-api-token。
需要权限提升的动作（重启 / 重装服务）交给 ocx 命令行处理。
"""

import json
import math
import plistlib
import platform
import uuid
import xml.etree.ElementTree as ET
import hashlib
import swiftbar_lock as fcntl
import time
import shlex
import socket
import ssl
import base64
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
import calendar
import urllib.error
import urllib.request
import urllib.parse
import unicodedata
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta

def detect_base():
    explicit = os.environ.get("OCX_BASE_URL", "").strip()
    if explicit:
        return explicit.rstrip("/")
    try:
        with open(os.path.join(os.path.expanduser((os.environ.get("OCX_HOME") or "~/.opencodex")), "runtime-port.json"), encoding="utf-8") as handle:
            port = int(json.load(handle).get("port", 10100))
        if 1 <= port <= 65535:
            return "http://127.0.0.1:%d" % port
    except (OSError, ValueError, TypeError, AttributeError):
        pass
    return "http://127.0.0.1:10100"


BASE = detect_base()
NATIVE_USAGE_URL = BASE + "/#usage"
PLUGIN = os.environ.get("OCX_PLUGIN_PATH") or (sys.argv[0] if sys.argv else "starmeter.30s.sh")
PLUGIN_DIR = os.path.dirname(os.path.abspath(PLUGIN))
# swiftbar:// links name the plugin as SwiftBar does: the file name up to its first dot.
# SwiftBar 2.1.0/2.1.1 match only that or the full path, not the whole file name.
SWIFTBAR_NAME = os.path.basename(PLUGIN).split('.')[0]
PANEL_APP = os.path.join(PLUGIN_DIR, ".opencodex-panel", "OpenCodexPanel.app")
# SwiftBar runs every visible file under its plugin folder, so installed assets live in the hidden one.
ASSET_DIR = next((path for path in (os.path.join(PLUGIN_DIR, ".opencodex-panel", "assets"), os.path.join(PLUGIN_DIR, "assets"), os.path.join(getattr(sys,"_MEIPASS",PLUGIN_DIR), "assets"))
                  if os.path.isdir(path)), os.path.join(PLUGIN_DIR, "assets"))
DEEPSEEK_LOGO_FILE = os.path.join(ASSET_DIR, "deepseek-logo.svg")
# Starmeter's own one-colour mark (scripts/make_logo.py): the menu bar entry and the rows about the plugin.
LOGO_MARK_FILE = os.path.join(ASSET_DIR, "starmeter-mark.svg")
LOGO_DIR = os.path.join(ASSET_DIR, "logos")
# Monochrome logos are template images so they follow light and dark menus.
BRAND_LOGOS = {'ChatGPT': ('openai.svg', True), 'Claude': ('claude.svg', False), 'MiniMax': ('minimax.svg', False),
               'Gemini': ('gemini.svg', False), 'Grok': ('grok.svg', True), 'Kimi': ('kimi.svg', True),
               'Qoder': ('qoder.svg', True), 'Grok Build': ('cursor.svg', True)}
# Every module's mark in the module list and on its homepage card: the tool's logo where LobeHub has one,
# a system symbol for the rest (the Windows panel shows only the logos).
MODULE_LOGOS = {'magpie': ('magpie.svg', True), 'opencodex': ('opencodex.svg', True), 'claude': ('claude.svg', False), 'codex': ('openai.svg', True),
                'opencode': ('opencode.svg', True), 'workbuddy': ('workbuddy.svg', True), 'qoder': ('qoder.svg', True),
                'gemini': ('gemini.svg', False), 'cursor': ('cursor.svg', True)}
MODULE_SYMBOLS = {'summary': 'chart.xyaxis.line', 'heatmap': 'square.grid.3x3.fill', 'opencodex': 'network',
                  'komari': 'server.rack', 'updates': 'arrow.down.circle', 'sessions': 'terminal'}

HOME = os.path.expanduser("~")
OCX_HOME = os.path.expanduser(os.environ.get("OCX_HOME") or os.path.join(HOME, ".opencodex"))
TOKEN_FILE = os.path.expanduser(os.environ.get("OCX_TOKEN_FILE") or os.path.join(OCX_HOME, "admin-api-token"))
CONFIG_FILE = os.path.join(OCX_HOME, "config.json")
SERVICE_LOG = os.path.join(OCX_HOME, "service.log")
RELEASES_URL = "https://github.com/lidge-jun/opencodex/releases/latest"
KOMARI_BASE_URL = os.environ.get("KOMARI_BASE_URL", "").rstrip("/")
VERSION = "5.26.1"
PRODUCT = "Starmeter"
MAC_APP = sys.platform=="darwin" and os.environ.get("OCX_MAC_APP")=="1"
AUTHOR = "timecatbit"
REPOSITORY = "https://github.com/timecatbit/starmeter"
# The repository regenerates its price tables daily from ccusage; plugins fetch the committed copies.
PRICING_URL = "https://raw.githubusercontent.com/timecatbit/starmeter/main/lib/"
PRICING_TABLES = ("codex-pricing.json", "model-pricing.json")
RELEASES_API = "https://api.github.com/repos/timecatbit/starmeter/releases/latest"


# Runtime files are installed alongside this script; the source checkout is never needed.
for _lib in (os.path.join(PLUGIN_DIR, '.opencodex-panel', 'lib'), os.path.join(PLUGIN_DIR, 'lib')):
    if os.path.isdir(_lib):
        sys.path.insert(0, _lib)
        break
import swiftbar_preferences as preferences
import swiftbar_catalog as catalog
import swiftbar_sources as sources
import swiftbar_accounts as accounts
import swiftbar_discovery as discovery
import swiftbar_config as connections
import swiftbar_claude as claude_desktop
import swiftbar_claude_usage as claude_records
import swiftbar_claude_live as claude_live
import swiftbar_claude_local as claude_local
import swiftbar_claude_oauth as claude_oauth
import swiftbar_terminal as terminal_jobs
import swiftbar_update_channels as update_channels
import swiftbar_desktop_updates as desktop_updates
import swiftbar_keys as keystore
import swiftbar_qoder as qoder
import swiftbar_cursor as cursor
import swiftbar_antigravity as antigravity
import swiftbar_alerts as alerts
import swiftbar_archive as usage_archive_store
import swiftbar_export as usage_export
import swiftbar_sessions as live_sessions
import swiftbar_status as service_status
import swiftbar_runtime
from swiftbar_time import parse_iso

swiftbar_runtime.trust_bundled_certificates()
KOMARI_BASE_URL = connections.monitor_url(KOMARI_BASE_URL)
STATE_DIR = os.path.expanduser(os.environ.get('OCX_STATE_DIR') or
    (os.path.join(os.environ['OCX_CACHE_DIR'], 'settings') if os.environ.get('OCX_CACHE_DIR') else
     os.path.join(HOME, 'Library', 'Application Support', 'SwiftBarToken')))
sources.PRICING_OVERRIDE = os.path.join(STATE_DIR, 'pricing')

# Set while one menu render runs, so it sees a single snapshot of settings and local metadata.
RENDER_MEMO = None
DESKTOP = None  # Optional in-process host; SwiftBar keeps its existing shell bridge.

def memoized(key, compute):
    if RENDER_MEMO is None:return compute()
    if key not in RENDER_MEMO:RENDER_MEMO[key]=compute()
    return RENDER_MEMO[key]

def view_settings():
    return memoized('settings',lambda:preferences.read(STATE_DIR))

def module_enabled(key):
    return key in view_settings()['visible']

def source_path(key):
    custom = view_settings()['paths'].get('claude-app' if key=='claude' else key)
    codex_home = os.path.expanduser(os.environ.get('CODEX_HOME') or os.path.join(HOME, '.codex'))
    defaults = {
        'opencodex': OCX_HOME,
        'claude': os.environ.get('CLAUDE_APP_DATA_DIR') or str(claude_desktop.default_root(HOME)),
        'codex': os.environ.get('CODEX_USAGE_DIR') or codex_home,
        'opencode': os.environ.get('OPENCODE_DATA_DIR') or os.path.join(os.path.expanduser(os.environ.get('XDG_DATA_HOME') or os.path.join(HOME, '.local', 'share')), 'opencode'),
        'deepseek-harness': str(sources.dsh_sessions_root(HOME)),
        'workbuddy': os.environ.get('WORKBUDDY_USAGE_DIR') or HOME,
        'qoder': os.environ.get('QODERCN_CONFIG_DIR') or os.path.join(HOME,'.qoder-cn'),
        'gemini': os.environ.get('GEMINI_USAGE_DIR') or os.path.join(HOME,'.gemini'),
        'magpie': str(sources.magpie_root(HOME)),
        'cursor': str(cursor.app_root(HOME)),
    }
    return os.path.expanduser(custom or defaults.get(key) or '')

def local_zone():
    from zoneinfo import ZoneInfo
    explicit = os.environ.get('OCX_TIMEZONE') or os.environ.get('TZ')
    if explicit:
        try: return ZoneInfo(explicit)
        except (ValueError, KeyError): pass
    if DESKTOP is not None:return DESKTOP.zone
    try:
        with open('/etc/localtime', 'rb') as handle: return ZoneInfo.from_file(handle)
    except (OSError, ValueError): return datetime.now().astimezone().tzinfo

def zone_key(zone, now=None):
    """A counting zone as range caches know it: its IANA name (the system's from where /etc/localtime points), else its
    offsets from UTC on the first of January and of July this year, in seconds."""
    if getattr(zone, 'key', None):return zone.key
    try:
        target = os.path.realpath('/etc/localtime')
        if 'zoneinfo/' in target and zone is not None and getattr(zone, 'key', 1) is None:return target.split('zoneinfo/', 1)[1]
    except OSError:pass
    year = datetime.fromtimestamp(now or time.time(), zone).year
    offset = lambda month: int(datetime(year, month, 1, 12, tzinfo=zone).utcoffset().total_seconds())
    return '%d/%d' % (offset(1), offset(7))

def range_cache_name(key=None):
    settings = view_settings()
    # A new price table changes every estimate, so each table's stamp is part of the cache key; a model
    # models.dev adds before ccusage does changes the stamp, not the ccusage commit.
    pricing = [sources.pricing(name).get('source', {}).get(field) for name in PRICING_TABLES for field in ('commit','committedAt')]
    scope = [('collector','ccusage-v2'), ('pricing', pricing), ('keep', settings['keepCleanedUsage'])] + [(k, source_path(k)) for k in preferences.USAGE if k in settings['visible']]
    if 'claude' in settings['visible']:scope.append(('claude-projects',[str(p) for p in claude_desktop.project_roots(HOME)]))
    # The counting time zone sets where each day begins: a change reads afresh, the system's too when no zone is set.
    scope.append(('zone', zone_key(local_zone())))
    fingerprint = hashlib.sha256(json.dumps(scope).encode()).hexdigest()[:12]
    return 'range_usage_' + (key or selected_range()) + '_' + fingerprint

def ocx_configured():
    return bool(os.environ.get('OCX_BASE_URL') or os.path.isfile(TOKEN_FILE) or os.path.isfile(os.path.join(OCX_HOME, 'runtime-port.json')))


def ocx_request_log():
    """OpenCodex's own log of the requests it carried, when it runs on this Mac; a remote one's isn't here."""
    path=os.path.join(OCX_HOME,'usage.jsonl')
    return path if urllib.parse.urlparse(BASE).hostname in ('127.0.0.1','localhost','::1') and os.path.isfile(path) else None

CACHE_SCOPE = hashlib.sha256(os.path.abspath(STATE_DIR).encode()).hexdigest()[:16]
CACHE_DIR = os.path.join(os.environ.get("OCX_CACHE_DIR") or tempfile.gettempdir(),
                         "opencodex-swiftbar-v5-%s-%s" % (getattr(os,'getuid',lambda:'user')(), CACHE_SCOPE))
UPDATE_STATUS_CACHE = os.path.join(CACHE_DIR, "badge.json")
# OpenCodex management endpoints are polled in the background; the health check gates the rest.
OPENCODEX_ENDPOINTS = {"healthz": ("/healthz", False), "ready": ("/readyz", False), "quota": ("/api/codex-auth/quota", True),
                       "accounts": ("/api/codex-auth/accounts", True), "active": ("/api/codex-auth/active", True)}
EXTERNAL_TTLS = {"provider_quotas": 300, "badge": 3600, "komari": 30, "app_updates": 21600, "self_update": 21600, "chatgpt": 300, "grok": 300, "minimax": 300, "kimi-api": 300, "qoder-api": 300, "claude-api": 1800, "claude_subscription":60, "qoder_subscription":60, "cursor_subscription":300, "gemini_subscription": 60, "sessions":30, "service_status":300, "exchange_rate":86400}
# Provider accounts read with the user's own key: Grok/Kimi balances, the MiniMax plan and Claude API spend.
ACCOUNT_SOURCES = ('grok', 'minimax', 'kimi-api', 'qoder-api', 'claude-api')
# APIs whose named extra keys are queried one by one, each in its own cache.
KEY_TTLS = {'deepseek': 300, 'kimi-api': 300, 'grok': 300, 'qoder-api': 300, 'claude-api': 1800}
EXTERNAL_TTLS.update({name: 30 for name in OPENCODEX_ENDPOINTS})
PENDING_READ = "正在后台读取"


def chatgpt_home():
    return os.path.abspath(os.path.expanduser(os.environ.get('OCX_CHATGPT_HOME') or os.environ.get('CODEX_HOME') or os.path.join(HOME,'.codex')))


def app_roots():
    return [os.path.join(HOME,'Applications'),'/Applications'] if sys.platform=='darwin' else []


def codex_binary():
    return discovery.chatgpt_codex(app_roots=app_roots())


def chatgpt_configured():
    return memoized('chatgpt-configured',chatgpt_login_present)


def chatgpt_login_present():
    auth=discovery.read_object(os.path.join(chatgpt_home(),'auth.json'))
    tokens=auth.get('tokens') if isinstance(auth.get('tokens'),dict) else {}
    return bool(codex_binary() and (auth.get('auth_mode') in ('chatgpt','chatgptAuthTokens') or tokens.get('access_token')))


def chatgpt_source():
    """A checked, configured OpenCodex supplies the ChatGPT accounts; otherwise the local login does."""
    return 'proxy' if module_enabled('opencodex') and ocx_configured() else 'client'


def connection_ready(key):
    """Configured at all: the classic connection or, for an API, any key added in the panel."""
    service=catalog.BY_KEY.get(key)
    if service and service.category=='API' and named_keys(key):return True
    return default_ready(key)


def default_ready(key):
    if key=='claude-subscription':return view_settings()['claudeOAuthUsage'] or claude_local.enabled(STATE_DIR) or bool(claude_desktop.subscription(source_path('claude')).get('windows'))
    if key=='qoder-subscription':return any(root.is_dir() for root in qoder.log_roots(HOME))
    if key=='cursor-subscription':return view_settings()['cursorUsage']
    # Antigravity's app has run here and noted where to ask it for the quota.
    if key=='gemini-subscription':return antigravity.present(HOME)
    if key in catalog.MANUAL_SUBSCRIPTIONS:return key in view_settings()['configuredSubscriptions']
    if key in catalog.PORTAL_APIS:return any(accounts.credential(name) for name in catalog.credential_names(key))
    if key=='chatgpt':return ocx_configured() if chatgpt_source()=='proxy' else chatgpt_configured()
    if key=='deepseek':
        if os.environ.get('DEEPSEEK_API_KEY') or os.environ.get('DEEPSEEK_API_KEY_FILE'):
            return bool(accounts.credential('DEEPSEEK_API_KEY'))
        return bool(opencodex_deepseek_key())
    if key=='komari':return bool(KOMARI_BASE_URL)
    if key=='grok':return bool(accounts.credential('XAI_MANAGEMENT_API_KEY') and os.environ.get('XAI_TEAM_ID','').strip())
    if key=='minimax':return bool(accounts.credential('MINIMAX_API_KEY'))
    if key=='kimi-api':return bool(accounts.credential('MOONSHOT_API_KEY'))
    if key=='qoder-api':return bool(accounts.credential('QODER_CN_API_KEY') and os.environ.get('QODER_CN_ORG_ID','').strip())
    if key=='claude-api':return bool(accounts.credential('ANTHROPIC_API_KEY'))
    return False


def opencodex_deepseek_key():
    """The DeepSeek key in OpenCodex's own config, when that provider points at the official API."""
    config=discovery.read_object(CONFIG_FILE);providers=config.get('providers') or {}
    provider=providers.get('deepseek') if isinstance(providers,dict) else {}
    if not isinstance(provider,dict) or str(provider.get('baseUrl') or '').rstrip('/') not in ('https://api.deepseek.com','https://api.deepseek.com/v1'):return ''
    return str(provider.get('apiKey') or '').strip()


def refresh_ttl(base):
    """Closed panels use a relaxed cadence; visible panels keep their normal TTL."""
    visible,battery=memoized('cadence',refresh_cadence)
    return base if visible else max(base,300 if battery else 180)


def refresh_cadence():
    if DESKTOP is not None:return DESKTOP.cadence()
    state=read_cache('panel-state')
    try:
        # A phone looking at the homepage (在手机上看) keeps the open panel's pace while it reads.
        until=state.get('phoneUntil')
        watched=state.get('visible') is True or (isinstance(until,(int,float)) and not isinstance(until,bool) and until>time.time())
        visible=watched and isinstance(state.get('pid'),int) and not isinstance(state['pid'],bool) and 0<state['pid']<=2**31-1
        if visible:os.kill(state['pid'],0)
    except OSError:visible=False
    if visible:return True,False
    power=read_cache('power-state');now=time.time()
    if now-power.get('checkedAt',0)>300:
        try:
            result=subprocess.run(['/usr/bin/pmset','-g','batt'],capture_output=True,text=True,timeout=2)
            power={'schema':1,'battery':"'Battery Power'" in result.stdout,'checkedAt':now}
            write_json_cache(cache_path('power-state'),power)
        except (OSError,subprocess.SubprocessError):pass
    return False,bool(power.get('battery'))


CONNECTION_KEYS={'app_updates':[], 'claude_subscription':[], 'qoder_subscription':[], 'cursor_subscription':[], 'gemini_subscription':[], 'chatgpt':['OCX_CHATGPT_HOME'], 'komari':['KOMARI_BASE_URL'], 'provider_quotas':['DEEPSEEK_API_KEY','DEEPSEEK_API_KEY_FILE'],
                 'grok':['XAI_MANAGEMENT_API_KEY','XAI_MANAGEMENT_API_KEY_FILE','XAI_TEAM_ID'],
                 'minimax':['MINIMAX_API_KEY','MINIMAX_API_KEY_FILE','MINIMAX_REGION'],
                 'kimi-api':['MOONSHOT_API_KEY','MOONSHOT_API_KEY_FILE','MOONSHOT_REGION'],
                 'qoder-api':['QODER_CN_API_KEY','QODER_CN_API_KEY_FILE','QODER_CN_ORG_ID'],
                 'claude-api':['ANTHROPIC_API_KEY','ANTHROPIC_API_KEY_FILE']}

def connection_fingerprint(name):
    return memoized(('connection',name),lambda:connection_digest(name))


def connection_digest(name):
    parts=[]
    if name=='app_updates':
        selected=selected_update_ids();parts.extend(selected);parts.extend([module_enabled('updates'),'channels-v6'])
        for key in selected:
            product=update_channels.product(key)
            if not product:continue
            if product['apps']:
                info=product_app_info(product);parts.append(info)
                if key=='chatgpt':
                    local=desktop_updates.chatgpt_release(HOME,info.get('CFBundleIdentifier'),sparkle_release) or {}
                    parts.append({k:local.get(k) for k in ('latest','build','releaseSource')})
                if key=='antigravity-ide':
                    app=product_app(product);parts.append(update_channels.app_commit(app) if app else None)
            if not product['commands']:continue
            binary=product_binary(product);parts.append(binary)
            try:
                stat=os.stat(binary);parts.extend([os.path.realpath(binary),stat.st_ino,stat.st_mtime_ns,stat.st_size])
            except (OSError,TypeError):parts.append('unavailable')
            if product['kind']=='cli' and binary:parts.append(update_channels.cli_channel(key,binary))
    # A tool's month for 本月回本: what the month's own figures depend on, and where the tool keeps its records.
    if name.startswith(PAYBACK_MONTH):parts.extend([range_cache_name('month'),source_path(name[len(PAYBACK_MONTH):])])
    if name=='claude_subscription':
        parts.extend([source_path('claude'),view_settings()['claudeLiveUsage'],view_settings()['claudeOAuthUsage'],os.environ.get('CLAUDE_CONFIG_DIR',''),'oauth-v1'])
        for filename in ('plan-usage-history.json','config.json',os.path.join(STATE_DIR,claude_local.SNAPSHOT)):
            try:
                stat=os.stat(os.path.join(source_path('claude'),filename));parts.extend([stat.st_mtime_ns,stat.st_size])
            except OSError:parts.append('unavailable')
    for key in CONNECTION_KEYS.get(name,[]):
        parts.append(os.environ.get(key,''))
        if key.endswith('_FILE') and os.environ.get(key):
            try:
                stat=os.stat(os.path.expanduser(os.environ[key]));parts.extend([stat.st_mtime_ns,stat.st_size])
            except OSError:parts.append('unavailable')
    if name=='chatgpt':
        parts.append(chatgpt_home())
        try:
            stat=os.stat(os.path.join(chatgpt_home(),'auth.json'));parts.extend([stat.st_mtime_ns,stat.st_size])
        except OSError:parts.append('unavailable')
    if name not in CONNECTION_KEYS or name=='provider_quotas':parts.extend([BASE,TOKEN_FILE])
    return hashlib.sha256(json.dumps(parts).encode()).hexdigest()


def sync_connection_cache():
    """Stable IPC directory; discard old service data when its connection changes."""
    previous=read_cache('connection-fingerprints');current={'schema':1}
    for name in CONNECTION_KEYS:
        fingerprint=connection_fingerprint(name);current[name]=fingerprint
        if previous.get(name)!=fingerprint:
            try:os.unlink(cache_path(name))
            except FileNotFoundError:pass
    current['proxy']=connection_fingerprint('proxy')
    if previous.get('proxy')!=current['proxy']:
        for name in tuple(OPENCODEX_ENDPOINTS)+('badge',):
            try:os.unlink(cache_path(name))
            except FileNotFoundError:pass
        from pathlib import Path
        for path in Path(CACHE_DIR).glob('range_usage_*.json'):path.unlink(missing_ok=True)
    write_json_cache(cache_path('connection-fingerprints'),current)


def macos_dark_mode():
    if sys.platform!='darwin':return False
    appearance = os.environ.get("OS_APPEARANCE", "").lower()
    if appearance in ("dark", "light"):
        return appearance == "dark"
    try:
        result = subprocess.run(
            ["/usr/bin/defaults", "read", "-g", "AppleInterfaceStyle"],
            capture_output=True, text=True, timeout=2,
        )
        return result.returncode == 0 and result.stdout.strip().lower() == "dark"
    except Exception:
        return False


# 文本使用 SwiftBar 原生的「浅色,深色」双配色，系统外观切换时无需等待插件刷新。
TEXT = "#24272D,#F2F3F5"
BLACK = "#111111,#F5F7FA"
RANK = "#24272D,#F2F3F5"
MUTED = "#6A707A,#ABAFB7"
FAINT = "#7B818B,#9A9FA8"
ACCENT = "#557BA7,#98B6DA"
SECONDARY = "#6938EF,#B692F6"
HERO_PURPLE = "#451A8A,#A78BFA"
KOMARI_ONLINE = "#2F7D50,#8AC6A4"
WARN = "#B54708,#FEC84B"
BAD = "#B42318,#FDA29B"
OK, INFO, DIM = ACCENT, MUTED, MUTED

# sfcolor 仍只传单色：SwiftBar 对双色 SF Symbol 有兼容问题，会闪现后消失。
DARK_MODE = macos_dark_mode()
if DARK_MODE:
    ICON_ACCENT, ICON_SECONDARY = "#84ADFF", "#B692F6"
    ICON_HERO, ICON_MUTED = "#A78BFA", "#D0D5DD"
else:
    ICON_ACCENT, ICON_SECONDARY = "#175CD3", "#6938EF"
    ICON_HERO, ICON_MUTED = "#451A8A", "#344054"


# ---------------------------------------------------------------------------
# 渲染工具
# ---------------------------------------------------------------------------
# 原生 SF Symbols：13pt regular 等比例居中到 14pt 透明画布，内嵌 2x PNG。
# 固定图标槽位让文字对齐；templateimage 由 SwiftBar 适配浅色、深色和选中状态。
# PNG 自带 14pt 尺寸，不再通过 width/height 二次栅格化或拉伸。
MENU_ICON_SIZE = 14
MENU_ICONS = {
    # "blank" keeps text-only rows aligned with rows that carry an icon.
    "tag": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAlFJREFUSA3NlktrFEEURuMbdwoRNSLOoBBRFBQXbgJJ1H/gyp/gL3Djwq0IcaFRdOHCxy4mCvFBzE4QFUVxoyBCFoIvUAwq+D5nmGqr255Od08QPzh0VXX1/frWra6Znp5/rAU1/XyuH9bAwkyM7/RfwgzYTmlxqle+s4WpB2EnZA2/MXYbzsNT+AGJFiWtcg0zWw0jsB9+gmNLInpp7233n3D9CLVk4CZMwGc4C8shKw0vgkajsAGqJtbKQrNJCGZLaXfSCm7Eplvply5fyEyzD2BmeWYGjOu5kv4l+AJHYSOUkjW7AiEz65WVYzvAVYiXbxX953AHBqFQZlbGzCAHwBdyBcwkzvQR/fvgRkrdsB+kWQPOwD6wHn4Gbvk8rWfwK7jUZhVnSfeP8goZzE4ybRDmMjPaafC51/AAOr0Yt9LyoSZch7BBrE83eszDLumevCAeVVfBeric3ZotI8YzuAvDkNJmepdhvsws1yh8Al/ebzGRRT8MfjMXoNvMYrNrxNsOlivRLlpjYNGHktF6jdjMvbAWUmaG3QTHYLZ95VJLmp2C9zAFxv3LjLHWObeb6z14B4egquLMbvFwR7MQ2Lptg4fwFqqYxmYu45xmzGnJEyI2PdIeL7pkzfqYnLuMnYLEpv6mFZnGZjeYq1ktubzWtGh5NTsBbpBpKL2MzM1VUU2DmR/1vJiFN4iX143kD+kAnAPNbkLXmREjpWDqeeh3+go8/iZhHVTeIDxTqF/c9ZfDH1KPPjMbh+PwArxfWlXezro1wP8qb2AG/n/9BrSCfQAVkN0aAAAAAElFTkSuQmCC",
    "info.circle": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAzxJREFUSA3FlVtoj2Ecx8ecTxs2Emtt1mJckJAbQ9HcyM1yQdQmdw5XbiwNhXbhzhVXDrlwQeRiqxU51ITUJEJZLbSTMWdjPp/1f/799+99//81i299ep/3fZ/n93ue3+F9c3L+sXJH4M81MmYEa4e9aDzGZQLMhqnwDXrhM/yAfhiAv9I4Vs+HXXAF3sJv+JW49nFtgr1QCm4oo+LC4vMCqII6KIFP8AU6E9fJXPMhDzxxN5xJEDbGbXaNZUoRNICh6oBm2APl4HsVNrWD8VVoh59wERZBmMcws3R2HgzbK6iFaRCkIUOdatBQboU74CZvwbCcavg4WACtsAlSpZMyWAsLQcepquDmNuj0Epj/WLm4Gqy+J7AO0jWPB9fA01+GpZCu4NTwHoGJ6RO8Nx+F0AI9cACiVMzDRrAVdLwaomR428HiMSLaH6JJ3G0GS16n9lqUnFcD52AnzIAomVPb6Du4ee+HSAenwQn1ECXzNwXMs23ghyCTtvPSVmkG5w/KvCl7qhJM9g1IlztcDp7KNUbiLjj3PUSpiYe9YNingz08EBx6LQIN2QrpMgeerATmQinMhAcQ57Ar8c41zvW+3zApDZofv4VfIV2G+iHUg/lrg/BtZRgpbVnxXrWtj2Qf+dDKywVPEuXU8NxPvP/INZs8jLnTkbaNXvJrYe6egqFdCaOhMowUQmcCezfp0BPdAx1ugNHQeoxY1UbFlAwq5NAj28jebwQLKFWGxb/CMigHw24hVMBisMpTZSirwXn2o1+dIdKgBixl83MMfBZkn+6Hx/AS/FWZ02dgMbnJ1Oau4b4DXsACSNoyhMqi+QB1oNPd0AZnQfWBH2VPEqLCcFBG5zmEU+j8EOTDQXgH2o+U5bsPXPwaaiHszjYwRDZxKoYvbKKScSv0wymwaLLKSSdAp2/gKBiWTJrFS0PuX8ZqvADFEDbLMF5OmgMaME/m1Nw1QBUUgL8cc74CDkMLdIPVfhIsunBqhsOT4V0FjeBp7VXzZa7diFdza8nb1DrdBoY9VtmO7C7zYAlsgTWJsXnzs9UON+E6PIIeMH+xyubQhc6xYHRilVr+PrPyNG4YPbknja1G3v0f/QEaprarhe2L0wAAAABJRU5ErkJggg==",
    "arrow.up.right": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAUtJREFUSA3tlbtOQkEQhlGsbAwJhYm+gRd8ACppqYyGgsrWt9GSV/AZtLKxs6dQC2wQGwttFL5fziabZWAXDqcwOZN8e5nZnT872bOnUimtrMCSFdiIrK8Rv4X9yLow/IOjB9dhIDZvsmC8In0r+Zbl9HwPjM9hz/Np+Avf8JX1Gu/CDWyDrDrtimkPSDsAVeMz65/pC7EGWd9BYm/QzcaFCPpiI4QO4bQowWMSu5NJ7ARkbdBpX2BtNk9MAh1Yq6DEhllS/2S4/uySVoKv02m+Niam7FcwV3BzCX2J3UEdPqAFTxCay2m+Yi4YbgrnqWLhvpl5iuARu1JONpPccsQEJXYPsTJauc2SWgudT2KLbqNbF/ZnOHRpHsPAovmqYi6nLpQe8yTLK5Yk4i9SKVSSEbjnyo/nGlv/rB0y6k9/AdZ3lkuw3Pz/KzABoQpaTRinkpYAAAAASUVORK5CYII=",
    "blank": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAACVJREFUSA3t0DEBAAAAwqD1T20IX4hAYcCAAQMGDBgwYMCAgX9gDFwAAfLJ3PEAAAAASUVORK5CYII=",
    "plus": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAL1JREFUSA1jYBgFIzEEIoGefgrEvuR4nokMTQFAPVJA7EOGXgZyLGSEWgSjSbKXHAtJsgBd8aiF6CFCMX/4Byl60g4Dhpk7EKOLIwelI5CjAMS3gPgoEOMC/4ESG4F4Ey4FIPFPQAxSSC38CGQoMmBB5gDZ+UDsAcT4fGgJlJcB4vtAfAaIcQGQo9fjkiRFfBVQMciwWaRogqkd/ql01IewuKYaPSSCFJQlyAbk+HA70DZQibSLbFtHNVIzBADOoCY1UxPtMwAAAABJRU5ErkJggg==",
    "sparkle.magnifyingglass": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAuxJREFUSA3t1MlvTVEcwPGaqZoapVTQoiE1Tyk1REJsCDaGWDViUyv/hYWVhV0tWFjRJqaEiCCGkogKYkq9VkMoSc1Fle9X3k2O6z63Em/FL/nk3vvueeec3zm/cwsK/sdfXoE+Kf315X0/RFfvv6InuHr/Db2KXAP6+wCUYgLGYDgK0YUPeIUn6MAbOJHUSBrQbIoxHytRjSr0h5167UY7mtCMq7gPJ/PbiA/o83hsQB1GIwMzeYF3GIKRmIhyuBLnUI9rsE3OiA84nZY7sQ3O+DzO4BY+YihcTrOcghVYlOWyOugRdCI13J/9eI1GLIfZRJMq4n4L3NMoBnLj827cxQNsRvQfbnPHMl65bC1YA7MIYyYPDbBd+M49d3n3wskewwgkho2j2MhNCU7jCroRhZkuxWzMgVlF/+3h/hlOohXzYJElRvQnX7ofxnFYbYNh0ZShBuswFhaU95XZZwvI6nUwq9V9dl8TI1yaimyLe1ztwIEWwkJahQWwM/fWSp6Bm3gEB3qPh7BqXeLECAe0Co0iuOnux2P4FXGgcfCdB97iuA0He4ovsC/fu8SfkBjhgHbg3rgcd2CZe3XWni8/a7Vwj4/CfXaSDuaKWChzs89OKDV20cI/noDZmGUYq3m4ge1wb8NwBbaiDW6Jy50axbQ4BTM7gBKEReW3tA5TEU7GwazwZrjcTtzVSA07qYF/7EA9LBoPt+F7M7d6DSczDTtwGVZ2Czw2OSM+Ew9+K2ahGp4pK64QnkULwsyrsAm1WA/bW51OYhCs3rf4JZx1PFyixXBP1sJOnsOl/gwLzTaeSbNvgwXn12kSXqIBe5DBTxHP0JdWnaVuJ5fQDmdvlu6jx8S9uoiDOIyzyKAcFVmeXzO1ba/D7IahFC6tHU5GGUbBDF0lmbXbcAFOyrPYBD8YfxxRp+E1qRNXwkIz42jQ69wvQd7CQS22RjhoF/xY5DUsrEocQif24Ue4RPkK+/bMmrHVbab/QHwHXkqfTLTgFiUAAAAASUVORK5CYII=",
    "square.grid.2x2": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAnhJREFUSA3tlsuLj1EYx8dt3BslSWEiZKERNYkFKwsSspHVz6SmkJWNrX9glrayRVlYTJSyIQtJbIQaU+OW+3WM2/h83jnndd7TMSumxFOf95zneb6/c3uf8860tf23v/0EJhU2YKwDphZyo8TeweeQUzsX2oOfNmrfw0gaLA26BsEOmJ8KQ3+Y9ipchG/QCXtgEeSLd1E34Tz4u8pykUEH64ZBnczm4c+BLngEJ6AF9yC3mQRc0Ca4kSdT39Wcg1WwMuMIvke1FbTbcB1WQ67dSUztQaitdKQzyLq7u7XqZ2dJ6KrRovbOmNt4xncXtVVyckMyAc6ET1g6Us99OswqbHh2iH0PrdppUNJaXFrUVk5pwgEy66FVKZoP4xbV0xBWuwJ6oDEwvu/7CwxBbaUJT5PdCFsgvzZe8gvgRJp3bC9s1snMYrkMt9J4PqA5y3steI/yvCsehGvgjhaDd9bjy7VfiT2GK+BHoLLSDp+TeQOjY5LG01J/AvH4XtEXLS9AF/cM6skUlSY8SnwbuMLc2gk8gAPwElrQA+7OT11qFpOLPwT3Y6I04T6SQ3AqipLWotkPy8EJd4MV2gf5iXjcx2AdjDthJ4JLcBZy8/gOw4KQsBIfwpngp80ynOOwMA2WdjgFwUd4mwpD33erxd/ZfoKS9rVCzKOtLX/RdeI3dPIjrob8kxMW11ya0JWV4g7gcWtx9bYxViWSh5WrRW3lxHdROeFhEewCJ22I8btAU6N5sTeAf4jza7GUmOYf6nGtl6wD+v9IzgtiJyEWwnb6AwWdv7No+qEDaovbrgN0HKz0WYsavxzDwfGE1P7qFfjx+BC0/0jzA4yVfou3O33QAAAAAElFTkSuQmCC",
    "arrow.clockwise": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAilJREFUSA3t1stLVFEcwPGpjCLtRaRIkbgKoyfoJsOQxk20qW2UBhFBbd25iFZtImrZJvRPMNqUIG0UIpIICjVIY9RND3tiCdn3Kw50T8Ode26toh98GOfc33nce3/njIXCvx5rIm9wPfl7sBlvI/vmSj9CryE8wvE8I8TeoXe1bWWyg3zOYBKZI3bCRUYew3d4h046i8yTxk64hcF3Yg5OWsR+PMQ7/JXYxCinMIgvWKpggLZmVI2alAyvteIajuIbLJYXK3838tmGJjRgHXKH5X8SJczjDvaiHL6K03Dyl3Di1cgVq+jViWlM4RxsK4eTncE4LJYe5J6Mvstlf5fP17howy/hY3YBTqRupL0WLqeHnTvxEf0Iq7idtvuYwNkK12mKC8v+Bp6jq0JXK9b2wwgXUyG9epOV9xTDqK2eHp8Rvuy1DLELbmz3XJ5wDPftPoTj/9ZgNbqfPiNvHKLjFVxGHRIRruAHV72zrYmsuC/1pLvor1gKu4YTej5agTuwPUzO+L2FPIvLA8HxEhFO6KoewKPqWCIz2xdPqA44rsXncZgaJvoOPuAeNiImekh+hQE0I1P478Nt+HNzHVn3mwf9E7yBezVrP1ILhQMYxXvchItIiyIXx7CAS6iWT0oyXF0bRrAI38d5eBKVw5zduAqfhtXdC/8FyR1N9LyFT7DEPWP9lXiGObgY2x/jBDbgj8MD3Tvpg4/NSX10JQziAtwG/2P5CfwEzTxmkA8hIYAAAAAASUVORK5CYII=",
    "arrow.down.circle": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAm1JREFUSA3llk2IjVEYxy+yImKMrxgfU6ZmIRYU5WsoKSWiJKVmJQsLpVkoCVtZ2CnKx0IhythhQxQpi7uRoogyKBrju+H3u72nuZ3Oe9/33rHiX785532e5zzn67mnqVT+dY0pucHJxG2BHuiGNvgNA1CFW9APX2BUmsrokzAETtCIj/iPwgRoSasY9RacZBjuwH5YDh0wD1ZCHzyAsJjn9BdDU9pN9HcwyW1YCkVaTcAjcMwgbIJSWkvUT3DgcSh7z4RWxsNpcOxnKNzpDILeZwOO0LaqMOkLEkxslOQMTld3Exrt7Dz+E5AndxqO11NKajZWj1K6khEjRmNejXwme96pi/8Eyco9kAVcpS1SmQnNEap3V0g4NnRoN2T963W20XavZQnWpxK9xOgRzE85I1vZHa5gnDkfhvH1O5yeGV8H519oQ66Qu1I/Yei7olibMWysM8YVvAOfRRIr5Irja3Fv+GvAnHgU3/fhF2zNfB6pV6D2geOu+BFpGd/6Hkf22qcvvs7tCecCbL6R38AC8Ol6BlbfMDyBdojl22vOC7HD70OQ68Tnzp+CT5bvrJO6UwtiCqTkO2zO3pSzE6Or/QpzUwHYZkIVTCJ3YRKktARjyJe3oNo9mOhiKkNmm0Z7D25A8gXBbpGEKzpFP1cL8QyBk+7NjSp2HMtyvKNtKwq3aDwK76fZSd3ZYXDBP2ANlNJBopzUgVaYBVOkRQT0g2Nc7B5oSu40HK//HJ2DbTALfCTGQQf407gMTuJkH6AHWpJ36g867NaEeTjhWbCSc+WZl1EnQTthHXSDleoiBqAK/t4uQXg76f6v+gNhAaIPP8QhtwAAAABJRU5ErkJggg==",
    "arrow.right.circle": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAl9JREFUSA3llkuoTVEYx7dnhDzzikNuUQZiQFFed2akZCCRYqKUUBgoCXMDI4oSRSGTy8QjM0VmRgZIUV5FuF51+f20l7a919pnn3NnfPXrnPV9//Wt17fWOVn2r9uQhgscj2499MJCmAw/4TU8glvQB/0wKJtE7xPwGRygjvfEj8IY6MpW0usVOMgA3IHdsAxaMAdWwEG4B2EyT/i+CDqyLai/gUluwxJoZ6sQPAD7fIR10MjWoPoBdjwOTc8ZaTYCToN9P0HblU5D9DbvcITPbi0M+pQEY+uSnCHo7K5DJysr53SlYXvdpajNxOtWyoKo4m/nRprnIVWVnqmT/5DS7MsFV/lsYnsQmdCiGpXoEKp3cyx+A6cJtsaCCZ/3zj72HRnRHMjjHlXFnuOx89xKpN6xl/AAXIPhJely2ua8X/L/bn7Ngx540S7ScDIpHhP7AiY+BUVr0dD/LDiLMxqaOxUUbSoNr0vM1PpAhDzjSqKQK1rxLxErmFXq1K7pq2Rl34XRULSlNMz5sOgM333xDVruTW0XQs/PaoxdcN9ec3p9KnYITzJYUWfZ9lzv7CdE4rq8MuZUW7EePM7WAphdiVYdO3DdBH8bY7YYZ8g3MSbQdwWc0QUbgzCLJBzRybo88wiGH9uddcI2sWPEnfgbSO3AnxQWjVth5XU6qCs7DA72HVZDI9uPykHtaIU1uSrz0fXlfZzsNujIXGnY3n6+n4MNMAN8JIZBC3yYL4ODOMF30AtdmWdqIYXVmjCFA56F6ZC06JMTUffg2wRrwb+JU8BJhL+J3rdL8AL+c/sFyHai7KTuw5wAAAAASUVORK5CYII=",
    "arrow.triangle.2.circlepath": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAnNJREFUSA3t1suLTmEcwPF3mHEJ4964RGlIKVYSCwvDRpKslA2yko0yNuYP8BfMwkK5xwYLl0nDKFm6jiJKxi1DbvO6jMsM3+90nvHW61xfK/nVp/Oc9zyX81zPWyr961GXsYPma0A9RkR+ch3EAL5HVy7JkdaglU/CXKzFCjSjETbyEndwCdfwFv0oFKMptRgH8QVl9OIpHqMHz2Ej39CNzZiK3DGGEhvwCp/wAPvQgiaMwjgswg6cx2s4vEcxG7nCN7Uh374dM5EUTs163IC9vYq0MmT5HV0k78KG84S9t4dfcQ7TkSlWkWtlppzVmabxk4vIVbwHaQuTLLXHUqpwOlxgM+Kqc48thKvzb8RhKrGXO+MqW8aDC1gTlyHj7+5dt4bzb4MdcJinYHh43W/uIzM8ghu8aCyg4HGchvWVcQLHMLRdGkm4snwYnCWdeYWRtzLmcXMfoa5wvcVvQ1tlGwlPkvDAq8fWbhSN7RT8iFDnO9KbrCyclZdJ3/YHogcXMcGbguEQnozK2ughnInuSxNJOLYezj70tPB+MmoJF84R7IcfgKrwbHwGh2J+1dNiPzifcyqLjqy4cd58q9VogEdTrfGeCvqSKvG7Zy/fYGNSxoRnfknWYWxCnuFHdaS2wsP3Hvwc5QkXWjvcFn7eMoVvuAs/4DeuDeORFsvJ0IV+3MQsZA4X0BY4/h9wHa1YgnqE8LhydR+AfzdcB1fQDLdcrnAOPOJOwd66AF7gIXyBbjyB/wo+R9e9XJvg1PwxYh9EuV3F7kd75pw4bG4Zh9iXsFc23IkO9KKM2EhrMBR0eJxbh9N0KDdIegAOpf5H6Rf0S4pILV0fQAAAAABJRU5ErkJggg==",
    "arrow.triangle.branch": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAb9JREFUSA3tlcsrRFEcx8f7NRbKgixINhYWYs1GUkrK32BtZWerJGsrhaXyWCjZWEgWhlI2ksdGXnlGyNvnyznTcRszc+/M7OZbn/md33n9zu93z70TCmWV5grkeParwC8yfV+OvaX9Zvz/TBkDwu5p7T19T3ZRvm0YO4Rth3f4MPYZOwB7EE89DPaD9hR5kAsjMAc/8gYM09tixqzZpXFnnTj2irFWKHfmqEo6fFQ6gasZHGXmahOnxO2I0dbBL+DEM3aGv+Lp++MW4h2ATqba74Oe3TQ0gX0uNKMqptUJG6DyqyLKSnuMQ0INM+MRpqAP1uEF1qAZXOmAvXAKNzALXbAFD9AGCdXIDGVUZWY2YBfBBq03/cq2A87hGsYgDJIu3gQUyAmiahYtwydMQinUwg7oyiuYsk2rathtFXSpBmEB9JwUzL67NNOrbrZ7hSPQBTmEOsiYlEkElJkYBV/yvoeJFuviLDmT5p12xpoqq7LTZdG305f8ZqjNj00Efe70vvpSkIDKTPIdTIuCBFQ5JWt/vSR/gwRMcuvY07IBY9clhd4gJb0knl6N7RTi+lqqvyV9yCt9rcpOzlQFvgH4O1SHNG+9hgAAAABJRU5ErkJggg==",
    "bolt.slash": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAfhJREFUSA3t1b9LVWEYwPGr5i0LlWsJBimIQ6NDk93+ApvKJXAogqLBH+iik4LSUiRu0RYphUhB6FDQJg4FQgTWUIODQwQOFkVXL+j3C/dAyD3XPOd10gc+nOs57/s8nvd9zjmZzHHsvwK5/YeEG3GbVD+RD5cyPpNFCviBVHd5kgTtOIG4aOXCd+zgSdyg/z3fx8ANjCBbZlId51ZgMXUhVZxl9hu4XKPYW/QF5yy0iVUEiUayvEYRE3CZjSFYzGt/MIBgcYZMi9jGFE5jBu9Lf1swh6Dhfs3DojZHAy5gE09xKOEePsMWZlEDi19F0x7ecaXu5nLlMPlduJyPYdE51MJljjo1OroSbkPiuM/MvxiGjfMIJl/AKVzGEBxnsd+4gUTRwywTfIH7Fi3VQ35b9B1sLO/+FfzHLJwozjHrK6Klio5vOeedjZWuLXNsxiBewi2oGFUxV2s5fwvny1z3GR2He+sSL+EafsE9Dh4fyGjjVMOi7p3PZguCRycZXd57eA6X8w4K+Ig2BI1psq3B59HCFnP5e2HTfEYHgkQ9WdaxCov5Eo/CDr4Ou/obLiJ1+HX3/WmxFfja+zfs0G742vsE3zqpwm4swg+vH+ByYVFfBpPw8Ukcl5hp29sc+cRZDjDxQalY/wHmpBp6hdk3kU2V5UhM3gUCt2r4UqkyXQAAAABJRU5ErkJggg==",
    "chart.bar.xaxis": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAYxJREFUSA3tlE0rRVEUho+PfIRI1I1S18DcxETKmO5cRsZmfocfwMzYxESmfgITKQwYKkmkRL6e99y1T+vu0j0n56Z03nqttdd591p7rbu3JKlQTaDgBLpy6IfR1JzuFv/ZrQu5vTnUy2g2YDf8hHvwCHYMu2T+ctyxSpPYKeO4xdqaPB3GSfQzDMBNOGYfNeZtqAkUQj/qEaOSCnGHWs9C37UKBT3uz/Ad6uSrcMLkT9gD82PTEwW0N45FkubSF1R3+zDE1EG9KSv0d8jU6vol3hmSK64T+rVO3acPBdBAuwS1VwXVwAnM4AtkwV84a+xdd/t1mVoK6m2VCV04j3idPmYv6LhfdodtD/z/C/pb+so8zmHN5vKIfYAX8B7qquttaq34NRyFgm5j2L+YRpLkA3tlfmaUxGOexaAF3rCnUP+k6zAUVKE7KG14p3rg0s7AaRi0l/g6bAZfcIWoxGVCXR5CHTCFH+kWkTmLl2XeSXQDj0NC3+ECwTDO8L0Me0aSlrGWkbTK8XcT+Abe30DCtvre0wAAAABJRU5ErkJggg==",
    "checkmark.circle": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAnlJREFUSA3llkuIT1Ecx/9eUZQ8ahBDiJI0CmWKYdhYKVloKKWUDQulSUrCzsLCQk1MiYVCLMYOS4qs2NgwFHmW97OGz2c6p+6c/733f/9/O771mXPP73He58y/VvvXNariBCcTtxm6YQlMg9/wGh7CDRiAr/BXmkr2SfgCdlDGe/xHYSK0pDVkvQI7GYJbsA9WQTvMhU7ohTsQB/OY72XQlHYQ/QNs5CYsh0ZaS8A9MOcTbIJKWkfULzDxOFTdZ0Jr46APzP0MDWfaRtDbkHCEslXFTp/QwKSyRs7idHTXoZmZpW0607i8rlKuZmF1KWVxbkSxcS+upzA7E+KeOvgPkHty94eAK5TNaCHB3+AjeD+ziqe3JxpHxw/KjeH7WsZW5fM0QRPgILxLEq6G+obEPlx9xl+XYN5wrdqf7YSZcxuyg4/Zq4P/bjRky+/B6YanytuDKQT5MPyEpWlCqPtAOKDBUB9RmKhz7AhrrbaV+hDsTux91I0/ltiz1TkhxgNVpxdYbCB70gzyKfPkugIrQHWCg3gE46FIK3HY5v28AF98nc4olW+ovkHwcXgAdtgFZYp55/OCDmG00Vwn9v7gfxnKM5SN5Dtsm7vyAhdgdNTeKdc+lUvnabQBO/XQlKkDZ2yvMPYyQTZ4oaCl6dhPgPtaJp/FuEWnygLn44z/bPeUBTbweXId+BtIX5+61HgNPJnNdurMDoOdec26oJIOEOX6m+ghSq8KpjotwjIA5jjYndCUnGlcXn8cnYMtMBN8xsZAO/TAJbATO/M97YaW5J56kOJsbbAIO+yHGVAo17yKvDLbYD34M9HT6iDiz0Tv20V4Dv+5/gBr66UjDgff5AAAAABJRU5ErkJggg==",
    "checkmark.seal.fill": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAeVJREFUSA3tlbsvBUEUxq9H4lF5RXAriY4I0agURChpxB+gouY/QBR6j4JSJLQolKLxisIjkdwrGhpCPCIEv7OZicma2Z3dRCNO8t1z5sz3zZmZPbs3k/nrVpTigKVoBkAtyINftXpWPwafCsv4NJtGFm8NUM6BLqb9CjnvogWOOnJto6AdlClOJz6r4rDbJ5FXyTv8BlhXYy83D0ufIK0ftFUqtCXJ9TnySdL9NrKrYKWNnDBnXcNVMOHamR0E10lFmi+N8QZ8n90uXNn4REizxzi2e+U9OwsJowrLxlpBOchZdJGvjNz5qUUUVXAGvtgscPGWAoblZzpCZFssB19O1gHeY7RdzAdmNk21Tlp8G7lhIIW1jRG8gkUQ96xqtMj0zQwege00Q4o4peZX1XjcwTfXOIJTovg/XDeZJ2AKJH4AsiE5yRqQ5moENq6plQasA5HWw+wHMIUSX4AqoG2LIMwxx1fMy8a87B6WKdbxNnn5sI845jVPvL52wm8r/g69IrnyW6D/QbxEJsnsUjP/Yg5CsW8x6xqugoehImmGB0lETZA3wQ2QDhXYGkk/M/nEad4l8RxwvgrMeVkvrGegi2gvrZ/1WiEFSZrG/DicMPZu/RT1AkkLvwtgElQEmf8f4wa+ADb+0H+YIgJqAAAAAElFTkSuQmCC",
    "circle": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAhZJREFUSA3lljlIXEEYx9cEKwPBA4zihYJCCtFGVPC2SSVIiiABWysLIaQLovYp7AQF0UIwIRbaJVoGtBVLI4KFMYKSywPW/P7Z+ZZd9+3b93ZflfzhtzM73/Vm5h0Ti/3rKgo4wcf4jcAgPIVyuIOvsA8fYRN+QUEqI/ot/AQV8OMC+wyUQF7qIeoUVCQO2zAJHVAH9dANr+Ez2MUc0m+FUHqJ9zUoySdoh1zqxWEPFPMdnkEg9eN1Cwqcg6D7jGusGBZAsT8g50wrcfrmAqZp85UV/UKCR35JFjHq6rYgzMzu59RMbXm1Sp6qZlRLKVo8PcINak918ZfgeedOOYf3tFHJ7t4xS/jAOrTDrr+RMlZo94NLMOSV6JhBLUGDlzHPsS7ilHPXK/7KGbXhUUkvCBU8soSpS2p9OUQly5W8462ICuj5k54kmkh+LZfljqUWPHAlOiMplUiiPZQsd1rBnYTt72fIdQtu9EmTLHfin/ttoo3Db6h1Y4U0bQRbvtJsid5h0EavZnMIOK6bRB9l5Zr3i2nEaB/bCT/HHLZZ7Cp2Bjod+Oo5Vi2F3qlhi2pmb0DFbqAPAukVXiqqwBWogVxqxkHnGsXoYschlDRTW14djpZhFKpAj9NDqAO9mNdBRVTsHAYhL2lPdSPZbJUwGyq4BPaw081U8pWTaUob0SPzAgZAx8QK0EXYMVHnnjU4gf9cfwAiTX7FlAV1ZQAAAABJRU5ErkJggg==",
    "circle.hexagongrid.fill": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAnxJREFUSA3llcmPTUEUh1+3NiSIDi1BTKHDX0B0LGzZEewsTGtsJBILxMpCLOztCBHDohEL/wCJECRIyCOCxBzzkOb7uu95Kbdf3ffulpN8XVXnV1Wnqt45txuNf90mdHHBHuZUzeuk/xWiaiMn9sNyGIKZ8B2+QFhZ/4bwNcS67XQWHIcf8LvgKu1S0HL6kjG5/t/9LIlAaXsFvy+T0y8VOk09azI9DZT2F6M9qdAXorW13rbeMeesDtpAhZ7VqgLeyGz4Cv9TuF6he/vatp4VTRiBeE6DHQZtAzShrB/Cl7VyWUxl5jIw097AW5gI78BTD8M5WACvCybRpvoFxvNhNvyCtIwaPTjCptHZBNvB1HfD83AaPJg1tgbUPZC3NfgZ6ANrVH0bhH6W/gl4AeNsL5605uIZL+L3FvsyuofyFSyTnxDrojWoBxpn9/HEpLT15IPwMKN7c2/0KKP75WmVSS+DsLnRKbXezhLJ6ZMLfV5pXQyn0PGzOGppwDvhLLXvGT+DnG7CqN+FdmbyPW8nrMT5GNLn/Mx4ZzFZvQmp/onxDtCGwExO9Y+Mt0LL0iztw7sKrK9BMEv9brrpAHwAf891EFl4mb6HsgR8CZNmLYQ+TP8aGHjU0oA6fOI5YInY3wOrwfo02AM4Aj5TO93EU7d+TaaXYOZ3ZbuY5anTJ3KTU8Xq3Rn9ZKHXbkySNFj0feJFcC+j+3ytMqDftXmbCFJuTRCfuOyP8YquoyQTb2Y29CAmSZVuktW2jazw4xunjvYYPpNtc0Y/Wug09cwvxBa4DT6fNXYQ+kEL/RZ9b61+AGZA1splUZ5obbqx/y1GwMBpmnfSmf6/2R9xw/k4t9lDBAAAAABJRU5ErkJggg==",
    "doc.on.doc": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAmlJREFUSA3t1kuIT1EcwPHr/VYzHouh/I1HUxYsSLEwxUZWZGWjLKxMJBY0lCwsxIJiIY81SVI2yILkUV7JW0KShcd4DRPG92v+/9u9939f6W83v/rM/95z7j3n3PM799wJgv4IggqTsA/P8BFdVR6/wTnMw2AUxoCCKyZTvwVr8BA38BO1aOVgLnrQgbPoxj/HbO68iUtoSmllOWXXcR+v4MDGIDMGZtb0VQziZyicvg99RXV/feL1OImdWItmpEbavNvJVIxGBebJvM3AS/xAMr5RsBkOaiOcjf14i8wYQk07nqA3xW/KLmIJarl3Sq9gIQzL18HpPYixiIVPU4uJHBxBBbvhDSdwCg5iASZhPt7hAaajHd9h7qbhPUZgJSy/AxdVXUyh5DNOJ2oc1DI4agdyGc9hrmbhKH6hN4UDbUEYyUVjTj+FtfUH5ynahEfYgaXYAGfHhqOOcT4OthlG7CQszT+4SrWdboPvqHnaBac5Gi6k5APFe49eXXB8j/qtMAUdeIHj1XN+sqPsE5ofV2B0xG5122EK9sI8usi+IjPKdGhDXRiJA0i+W76vw7AK1+DqzYwyHXrzXazGCth4MsZTMAHuSrlRtkNzdaYqrcELFDbDac+NaE5yL2xU5f/s0JxHP2V/x1x2Sss8oDuS257b3xwsxmPENvtGdjicxvdgFIzX6IR7axiN7NCN2k3A99N38ym+IBaN7ND39RZux3pInEQXjbtJD1pQuLwj7biX+jkyV3aaG9En7OZKN+ZF8BPlF6GoAe9vg4vkMGL54jw3fNqZ8IPrVuYTF/G/AP+tOIRW9EfwB8n3i//zpMa2AAAAAElFTkSuQmCC",
    "doc.plaintext": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAblJREFUSA3tljsvREEUx9crCFqReFU+gEQjCmqVht4HWBFfQKnV+AIaoVGotB6hUCg8KokQChrxjLffP7uz2czeed0S/+S3O5k5c86cmXvP3ELht6vOkWAr/YPQCQ0OG7v7m45nOIVL+IKgGrEYgTOQgzy8MW8eOqBGdobKaBWGYQs24RViVI9RL0xBD4zCPnyAU32MPMAJaFvzaI5J9zALbbYDrapayrgFbuCleiChfYWtslIw239BZ5YlnZ2kB0bbpHO1t5+uis5pHcJjpcfRcAU05jr4CViAmtUaI/63YQZ0FF6FAt4xe7GM11HsoG/VsT6S7EIZNuNtCCbBt7hjxtdBD5tXoYBNzO4GBfUFVBC9s0GFAuqpWysTdBZjEFp1jI8km1CG7XgbhyKYxb3TXoFlSC4OoYByrspxACagqsgFeGsk45kKBVTh3i2T6SC106w6dV5u+/+AubfONTFrS3U1hR4mlz/160rTVSY/5pqjWZId8JNu3RD9MFAySfpVMJVBXeK3UPMhZWfyhNEGTIPevSPQR1GMlJXqrvlM2aEdVRi6MFyCa1DGZmti/rXgPRgDFf4/qB9wQF1FVdupGAAAAABJRU5ErkJggg==",
    "doc.text": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAidJREFUSA3llj1LHUEUhldj0ICSCCKSgNfGxi4SUFEhCvkBIaCFVbr4A7SIprAQC2MVLEStRMFGizR2KSIEQgoVEQQlXJDgFyoRP2Lix/Pq3XB39mN21UpfeNg7Z87M2XNmduY6zl1XTkiCj7A/h1J4YPic0t6AZdgx+hI38xhRD6twbmGe/hbIhdgyM1RGk1AHX2EG/oCrfH68htqMIc2zDb7DWcaW6FGO9z4sgcpqqhDDEHyDUZDfAqgqZukx+WWWQxkXwCYc+d3/W7SOqsQHUFVGoBG0JJEyA7rOWr8wuX0q4RR8hMegoE3wEEIVFjB0gNGh4APQB6qMgr6C0PLeNCBzX+7mTzx71EDD8AICg143oMpmlk6BuuEExkEb0CfrIhsjjmnvQjWMQdCHX4Jdu7kZJsCz+ZIG/McECiQ1gNbNlEqpT0q7N7Cs2QNSNP7Cl2xjwt+t+CvzLigyx153Dc15YrdtJdULPYEK0KEQpjU6tkEHQqRsAZ8y+j20R87iONP0d8KKxc96FOnNO6AfojJUdjqDrbJlqAkO4Kd1ppgOtoC6jqqgBqIy1N04B4cQKVvAYka/gXeRs1wd4r34pC1+1jVcZwIdV+JWFPQd6gawZR4VXKeLyq95hEdmQH1He5CCSo9nvIaC6abQkbcFvr8dZibakZ/hLfyARdDpH0fK6hnolvgNs+A5uGkHqgzrIPwCZeyWJs5TL6z/Oy/BvL4w3QddABlUa1stTkx9AAAAAElFTkSuQmCC",
    "exclamationmark.triangle": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAkJJREFUSA3tlV9ojlEcx4eJrS01IRklyUQutDQXtFystItNKcWNktrFrqVwq9SWqF1RJhdSbnCjXFBLSluplQspU7S2sj+ZTcP4fOp59p6dve/D3vddUb716ZzzO/+e8zu/33kqKv7rL/DASr5hdbHfsWqJE9cxfjfsgzmYhh+wLKpi1W6YgSkYhTZYAcuiU6z6E15AF4wk1FOWXVtZcQjewmZQJ8DT9sIaKJu85yvwDTqDVQ2cJ/AVDgX2kqt7WGEM+qEG/ACDRzXDJDwG+0qWrroNRuPxZLX9lJ403fQOdSM17adavA4zVZd5gspkmZuUBs+RpL2X0ogdgPWJrajC4HgF78HcS+WJ3bAlNVB2gKe8BkWnyXkmm9yXINQNGm7YHBjrqD8HT3ogsP9xdRcj38EgbIlm9dB2w4OR/Rht0+QeLClNfCuvw3c4C7GuYnBDgydUFY0H4Ct0NOz4Xb2dAV/gLqzNM/gyNjfUC7F2YBiGN7Ah7rRtToWqpmEUeidn4CPE+oxhAh6Cj0Eo7T4IpojufQaZMtpmQbelaRBPqMXQFBuD9ibqr8GT7gzsi6obseiKD7B9UW/OoEtfQpqHuZ5c7TRV3W5EF9RFesylc5CVS7foN6BaoZB8hfpgHBoLDfK+hsB7zJKvSQPkC6hwng+Dp/QfOq/wntzIh9hTZukTnT7mLpYlY0F55/MKN3yE9SQ8Be+xFBn9aZ6am3m1Det98JQ+2KXiR1+ABa6Pg0O3mkflkC73o1PXlmPNf2CNX64tenGN49uXAAAAAElFTkSuQmCC",
    "folder": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAXVJREFUSA3tlc0qRVEUx4/Pi6QMuIkiMfAMMjLwCAZ3YGBqaKSUkhEDD6AoeQIPIMWEDCSSKGVAoeQjyefvfzr7tNKts885E+X869fad7X2Wmevuz+CoFDRgZQdqPkV38LvNqiL/N/Yd7iHr8iXy9iCZTKNwRA0m6wPjLfhAB6NP9PQFpwlwwycwmuUrRarD2mCediFD/DRG0F3oA+OZQte4X2CcbiOIhqxozAF/XAGz5Ak/RWK24ENuIVQ9W6A7YItODI+DddhHyagG7TqJGkhPbAUBS67CXaF+qpVmIRB0Oqy6oWJWuEhXMAIhLIrdD7t0kVodY4M9oY5FbiEDohVraC2/2YckW3gjpCs7WJQraA2zkq2OsmzfDZAcpYUEUXBFM3yC/1fLdVx6PRrjFeUuqdDr7yx7DncwzsMC6CLPI902PXM9cIaxLK3gIrNQR+UII+UV7fMCUzDMYSyBRvwDEA7aJxXejf1Hp7DZ95kxfy/04Efq586e8WkUCcAAAAASUVORK5CYII=",
    "gauge.with.dots.needle.67percent": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAs5JREFUSA3llUuIjWEYx88YtxAxk8tkxiCXKLlELjHMzoaShSYakZKFhcJCJJQFZcFKucVCIZthoRnFRpGViR1DUQblOu7D78f36j3ffGfmnLHjX7/zPu/zPO/le28nl/vXVVbkBw4jbyXUwzSogB/QDq3QDE3QAX+lEbQ+Ah/AAbrjNfF9MBh6pcW0eg4O0gnXYSvMgxoYBwthJ9yCMJmH2DOgJK0l+zPYSQvMgp60hIQ7YJt3sByK0lKyvoIND0DWPu/GvxnS6ofjONj2PfT4paNIepk02EuZpf44P0FbVjDxhUEfUR/STV7uBEFndwXCl63GPgzlEDQTY1KoJOV8yoGJ7ZeG5XWVMlWF16WUKVHGDexOqI58sTmUyilwzz1MQe6pk38DmSd3W5JwiTLWWCqexizV4WwDO94BaYXT25AOWL8KNlxnpQcNIH4IvoNtbkIfSMtJGHeruugJHoO1XSL5Dk/ePTBX3kItZGkBTnNuZwU9eQbdcHUQHoCvTdB0jPSrsz4EKX32HsOmxOee2mdbUs9bhrAkJqiRMBq8BkErMAaFCuVlOB3VjXm1wiRDX2VRzh/zGZYJHpKgvsFIyjmUX8A8t6AS0orbzCVo7t2QFL7K+v3E6X0K+haMpLShz9xGmA0+EmnFbdxDFfr+XUt+d1E6m7N53lzOezY+5cuqTsXp6Y3VQsU+N8TOYE/E8IJ/hOrgpLwGPgZVkS9tLsJhx8eigK9R6G945M8zL1Kz4bnIuwX7PKRnH6X8OihNODxUykPSDPZ1FApqApFw7LP+DQo2TAX2U3ewF1CRinWp+li7FC5jqYP6ZXvAwTzNdVCUtpPloDb0EMVXhWqmJuN1WW3jZBuhJPmlYXk7sM/AKhgDXqdyqIEGuAAO4mCvoB56JffUgxS+1g4L4YAnwdepoFzzYuSVWQPLwPeyEpxEO7SC982T/BT+c/0EaKaudzcqGRMAAAAASUVORK5CYII=",
    "key": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAjBJREFUSA3d1T1IVWEcx/FrmaZlWVFoSxAiGQ3iYAQhIRE1NaRTODgVbYZBKTnq4KiISNAQBbXWEESNLUmghS4pGJT0qqllr9b3Cx6US+flnnsnf/Dh3HPPfZ7n/s/zPOdkMhs9RQkL3MzvDqAVJ7ET8xjFCF5jBQVJOb10wwF+4gWe4CWW8AlXsAd5Zzs9dOEbHqARwV3xWIuH8HoftiF1ttCyGV9xEw5utZ2wwg5Y1Q7cxhyaUIxUsbO7eIOa1R7qOI7hL57jLMwReH4LuxGaTaFXMpkyrh2FA7xa/d1njlNwgXichnE+J3EMtgtNVPmuzF2wwiDv+NAOb+MXLCCI16zOdqGJGvAPreywOqu1Ayk7e/nC720Xmqhb+p1Wz1AP92BU6rh4GE9hu1QpodUZLGMYZfhfKvjSxeL8HkfUXeNydJyrXiziHqxifQ5ych9evw63Td5x/7mp3dxW0QaruAyfMrO4gEoULD4ETmMGl+DttvK3cCtErQUuryXpD3/RxOqcT+O5+86nUA8OIXjk8TE8SQfM7sEnzR1cQwMG4EqNTdoB7dj95i11wezHVsQmnwFP0Xs/fuAixhGbtHvGilqwD+cxCp+vsUlboYvGl7FboQolSJRcBwxW4gd6H8Ij3MAJuHVik+uA6zv8zYmVOi0OFvwZPoYnlzl0VTpPTfDtfg7NcME8hre4oPEh3Q5fQQ78HldRisSJfFlm9WIFE/gIp2IQzl/q1xFtN2D+Aa8cbfmQKhvWAAAAAElFTkSuQmCC",
    "lock.fill": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAXNJREFUSA3tlrtKxEAUhuN6Be+KVoIgqGArVlosPoAIdjaiL+DLCPbiA4ignSBYWAgWotgGBEFtVPCG1+/HDGxcz2xisljs/vAxyZzb5mRmskFQ1z92oI/ay7AH53AE6zAKjZCbCmSaggP4hCe4gfvo/ppxCTohF02QZR9UYBOGQOqABbiAW5iHVsgkJViFB9iANvipFSZC2IFxyKR+orfhDGaNTPpRu6AOFMGrgtcaBC3Yx0AtOzZ8X5g/hVcYhmYwVamgVl83KNmdmeXbJp8e8Ob0GqMCbslrhVr6iAzybbCcNJ+koC8+ta3JE9GObQ40anOvgaVJDF0wA1sQgntqLiurFxedImpjWkJiRsDbWuwxaXNfQdpizn+R2N/2rPkO9fIH4a8aINAttliOai0as53VKhh7qtKbesHSbuRyXbst1QZ+zNBDxSpHmayW6ht3UuadbOINN32wlSOxdKhPwyE8gzuyfOM7fpegvyQ68GtUX91ZWu8JDAzuAAAAAElFTkSuQmCC",
    "macwindow": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAYxJREFUSA3tlblKBEEQhtcDvHUFQQQR0UzURDRejPYBNvFKfQJD38LMyAtzEwMxMFYMTETdSCNR8AJRA4/vH3qke+xgjk1k54dve7qq+tgapqpQyJVnIGEGGjzxRWzd0AQ+v2eJ1/SJ9QUeba+9oQ4YhxKMQSdk0RuLL+EQzuALnH8wwXwL+uEG3iGt9EdaYRhuYQ7OwdEOs1dYgQHogkZDhxmVhXbLHvqjo+IGYRV08XX4ozssJ6DFfbBkRi1cBL3XUZiHNoijZoIuoOoL1kveNY5ZE1RirMAVTMIy6L0MQVztE/jgC/7GuGkcLYwzoFHpnAbdtgemQFmIqz0Cn8JgbeLTB8Zj49CzUi09w2nwlPInyU1THuEuyw9081GDWX2lVCWotwZZi26hPb11Wd+XCu1IdEWGubqO2tNRuIf94a9hVJHdhgNQbVX1SSN1CzWAMqjNad9AcoRS410AFWq1KPsyTBNJ++qy96ByuQFqxk4/1Fy1UoVZnSHLgSwPGq4OuYbfWipHrv+dgR9FcDuVOWh63QAAAABJRU5ErkJggg==",
    "menubar.rectangle": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAVBJREFUSA3tlbFOAkEQhk+hsDCANsbGEErRd4DG2FkbLKyoKOh8Cis7K4H4ApaEghegsDFaamWURGOiEhLE7z89s2u2uWNjQrw/+bjsHDtzM3s3EwSp0grErMCC4/8FbDnIgOu+Y4vTNMH6Ak/mXdOhAmxBBTZhGWbRO5tvoAeX8AFWBtus27AGdzCCpFIiS1CEe9iHKwiy+vnWEVdleAzn8ABTSCIFXIdDaEAT6mAF3GH9Cm+wBz70jJMxVCNnepJIOuQhXEcGT9cyfhZh9bc/lU9nqJfHJxf4U6ahzDOUQUGVqU9Z74FS/VOlAb2X+3+VVL1zxXsNv3w6+/KAYGq0JY9BNXU0nvqRT/PDP8F4Ch3ogo/mvYsfjTn5DWX2Ug3eGhyARpT5MCxjSX7VYR6hBWegYWzNQ63zsAGa+LMEZHs4cBXkFn56qW6kmu8KfAJbDjUB/rtJhQAAAABJRU5ErkJggg==",
    "pause.circle": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAlNJREFUSA3llj1oU1EYhqMiCAqiFlulRrBgoajUoVIL1jZ1cRKKBZGCq5ODIIKDiLVdHBzcChZKHYS21KFuVYcODq7iqJODVaGiVlSIPm88bzxJk5vcmEk/eO797vd7zrnn/mQy/7psqHOC24k7Aznogl3wE1bgBSzBIqzBX8lOsu/AF1CDJFbx34St0JCcIOstqEkensAlOAZZ2A99cBWegQfzCv0IpJJRor+BijyGo1BL+gl4Dsr5BKehLhkg6gco8RbUe58JzWyGSVDuZ6g501aC3oeEG5wbFTd9TYFtSUXu4dToHkGamZXX1Ey9vFqlirIXq5ZSdJZFbOH6GoyDNo1lCGUCLkP5AHVPNfiPUHHnKkkB81AuPRjkE9ORUxvK9rbIbtW797wNG61wPhX0h5HNajz6OCe2x7rzFoKilShInHwo2JbDuRkn1zrsYnHD3cH4xs4mnF3LtTNxQ+u6J80S1yout5uogZ4/SaWb/9uT/uharl0yw5ehXm/6ulUzjgePa5c0fBqc+gwliZcpKcY+13Jt2wvnDo55+Ar7CpY/B72e7oLeRH585B2BKbgNmyCWbi5cb0fsiPU5LjSD+7GxAV2bRB9l1dJAq8oBPP7YXqwaVdsxRoiavQP9HSTKWbxaCr1T0zbVzK6Dmn2Hk1CXXCFKTZU4A+1QSw4SoP8a5WiwFyCVaKZe3jX0aRiGPaDnV5skC3oxz4KaqNkHyEFDonuqjeTZqmA11HAK/LCjrpfiK2e9q8TSwdU5GAT9JraABuHfRH2mHoDfnaj/q/wC7BKGx5LQxDUAAAAASUVORK5CYII=",
    "person.crop.circle": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAmZJREFUSA3llkuoTVEYxzeXkqvkEZJXrlKKGFCU12ViZGIgKebKQElmSKYGZkQJpRCJlFzXTBEjQzlJ5P2IS16X3y9rZZ3d2mdv7oyvfu21vv+3vvVe5xTFv27DGk5wLHHroRfmwQT4Ac/hHlyDS/ARhmTjaX0QBsAOOvEWfR90w1/Zclo9AzsZhOuwHZbADJgJy2AX3IQ4mAeUF8Af2WaiP4NJ+mAR1NkKAm6Dbd7DOmhkq4j6CjbcD033mdBiJBwG236A2plOJuhlaLCHb9m6cGyFU3AcNkBuQLHTFvoYqLSjKI7uMpQTjcLXH3RjImcoD4fUnGlcXlcpa1PxupQyNxNxAF/spPzdlol3T417B90ZvdgRAs7lRHxPg17uzPrdijbx9G6KeroUa4PzQhST72jK7m+V9VQI54N/TU5/hNPRzsqI7qevSG52+lqZNrqWgvotK1o6w0m/XMXj8E0/NrqSOkrlKi3mirnbmn2hZuIRbd7fFQ+SB8CYFF8jD1zOpuM09mFOfBLEaTkx+Obz9aH+Bp5mr88cqLLFCHZ4JxdgIkUvc525Cl11Qei+veY8EWPTPewPTn+G6swZfq8LQo+5Yu62Jj3UBuETuPapLaSyF65CC97Aa7gPLutuKD8Wton5xlHO2lm8LsHJoLpnN0BfHSa/CLPBaxS36BDlSjN4AEx+BDrdvaoBOHv3TP0F+O+go3loHG1VwqZ+r9nKjj0l4k7KQ+nUK7Mlydeo6Ezj8jadlXGvoLdRD5kg99SD1GS2zuoYTIFK8zQ1Ma/MRlgN/k2cCA4i/k3so3wa4ttJ8X+1nwjp7IM/5lpVAAAAAElFTkSuQmCC",
    "play.circle": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAm1JREFUSA3llk2ITmEUxy+aLCjNRzGMoVGmLERqQs0MYzZjo2QxSdkiWSgpapKPLYtpNiZTYqEQaWY3w8JCsVKTpZGyMAjNh68Mv7/3Obf7zpz73ntfO0793ufc85yP5/PeN4r+dVmUc4Ir8NsHXbAJ6uEXTMI4jMIwzMJfSR3RV2AGVKASn+g/D8ugKmkn6i2oyBw8hBPQBs2wDnbCaXgCNpiX6JuhkBzC+xsoyRhshSzpwOEZKGYKeiCX7MLrByjwIuTdZ1yjGrgKip2GzJmuxOl9CDhHW61Y0QkSLK+U5BqdGt0IFJnZ/JyaqS2vVsmV1Vi1lKLV8dB1uAxrnT7PpD3V4D+De3JPBoe7tJ4cxWh7cwZ9qec0z2an96DZF5tC2x30+wmbp2q0l0AXfq/nkLDdC/qehC1WX6NpButjS7liM5RPkgc8t5S7xk87gu/T2JJQvoZObbgnaQVVXLHHnCC9INT/yvqSS2q6HIqK9nONE2S54hNvReSr+ydZVWpy/z7HUyfyrBNhuSx3lCz4IgRsdwI900eMx2EbPPYcsGkPJZa7rOCjUt+fz1BQ3WYO6yBshAH4CWmiT5rEcpeewu8GWiX7At7l1mh1zDWjPLIFJ8tXmxZwhw5t9M00h5x2HRJ9lJWrv1JMC532sT1SyTGj7wL9KvYO6jN8owM4aCn0Ti1aVDPrAxX7Dp2QS07hpaIKvAFNkCU6RPpfoxgN9jAUEs3Ulld/jq7DfmgEXacl0Ax6Md8GFVGxD9AFVYn2VAfJZquEaajgENhlR10o8StnYVeZRVemF3aDvosNoEFMwjiMwS14A/+5/AZscJqLoj15/wAAAABJRU5ErkJggg==",
    "play.fill": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAUxJREFUSA1jYBjugBmLBxmBYkZADKI/Y5GnutBsoIn/gfgvEC8EYkkgpin4AjQdZCEMg3xZCcTsQEwTALMInb4HtC2IFjaiW4TO3we0VI+aFqNbgI3/B2jhdCAWoYbF2CzAJfYeaGEBELNSYjEuw/GJ3wBa6EmupfgMJiS3DWipOqkWEzKUkPwvoIV9QCxArMWEDCRW/jXQwhQgBpVYeAGxBhKrDpSa8QJiDSJW3XO8tgEliTWIGHU/geYl0svCXUCLtAhZBpInxuX41NwGmuFHjEUwNfgMwyf3EWhAKRCzwQwilsZnKDY5UL05F4jFibUAXR02Q3GJHQZqBrUOKAK4DEcWfwi0IZwiW5A0IxuMzv4KVFcHxJxI6ilmolsC4y8FmixDselYDHgFFINZAqJPA7EVFnVUE0oFmgRK4teBOAGICRa+QDWjAB4CAJIIHurf1KP0AAAAAElFTkSuQmCC",
    "restart": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAaZJREFUSA3dlT0oRWEYx2+EMvjI16Ck5GMgGayKIoMkGY2SskjYTDZJJkpGi0FJskiyGCUpiRgJiVi4xO+53aeeKx/vOee9JU/9znnec8/5/3q65yMW+++V6XnAZvI64RKePGenxNWx2oT3JMcpv3pcFJI1B3FQme5LPHpi8lcMw60RyVTjZl1O76XaSTkCneSOfgSyoNYcjyysJmzdBL7Sz0MRaHkR5pM2A8+gU23R18PniiTMIG0QrkFFp/Td8F2FFraSeAAqeqAfg2z4qQILK0lbBRW90S9CKbiUszCHtEmQSVS2Q98IQcpZuEJqHER2Dr0QppyFF6TrZP1hTMlrnIV9XHBjpLv0TcmQIDtnoYRWwDLopHLDLEEZuFYgoYa20OyDiuVGmoDfHglOCf9qk4d+AK5AxWf0PfBThZrQBuaxmAb7Wttm3WBPMn1koWZV0ayBTisv7gUoBlvehBraRnMIKr6nHwX5NEl5F0qofHyHwD5GJ6y7IC1CchNVwHYWXkAnth/myB/ghOWLTQ3HNoxU5PIM50Jaq4P0PXiEqbSa/nT4B5afkFIGTrnIAAAAAElFTkSuQmCC",
    "safari": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAolJREFUSA3llkuoTVEYx4/XiJJHecQlQhkIRSjuoyRRSgYSKSOjO1AY3EiYG5gpIgbKc3Ax4JJHyXNkjBTlVV7XM5ffj7Xu3c5Ze599jxlf/c5a5/v+3/r2eu12pfKv24CSExyObhW0wUwYBT/gBTyAS9AJH+GvbCTZ+6AbLFDEG+K7YSg0ZIvJeg4W6YHL0A7zoQkmwSLYDjchPsxD+rOgX7Ye9RdwkC6YA/VsCYI7YM57WA6lrAXVNzBxL5TdZ6SVIXAAzP0AdWc6BtGrkLCLtlGLRR8xwLCiQQ4S9OnOQX9mNg/9WbgPmjONy+sqJW08XpdSZiQVtU4PzQXwIeU0RHNP9b2F5MndEgSnaOtZCwIPUywU27lVifH0rqvy//p7PgywIRUMvum014MuFomt21Bt23AYd6tq7Akeg5NrIn2Ou3TVXIW4R7Hggj5Zb28hPeO3ez2ZzucQdMNTtgKnyWdC0EPlQPouBl914wvC+OMYGBg7tLGvIGU7gvNdaNV517Q9v5ua3zhW8sQ/Q65gQk1apbI0xIx/h8NwAvzv8uaZ10XNvZTAN77BNYngtRAznsV9nJbQR1d70B+NjmzbkRNsDv5soVv4VmaTc/pdIXdTKj4VZw98gokZQZy5BW/AskysqDubYBxvRJ7wJAEHPhYEg2m74Qq0Bl+ZxkMSH3R/UcIUghaw6OYgzLsmIZxsPLWO8RL8Oig0D41L4Ts1Fi1MyASd2U6w2FdohlK2FZVFTfSEpa4K7j/M114nmOPDboR+mTONy+vH0RFYDePAl8QgaAJfzN5Ji1jsNbRBQ+aeepDibB0wDwsegrGQa655GfPKrIVW8DNxNPgQ8TPR+3YcnsJ/bj8BTPS/JJiXOjoAAAAASUVORK5CYII=",
    "server.rack": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAdRJREFUSA3tlTsvREEUx9dzCRKPYiUam0gUokAhUYpoRK3RiEL4AqvcTqFR6TUaFQWJDyDxFiQbERIaEc8gHvH8/Td3ZHbWhr13K9mT/O7MOXPOmcc9904olJf8CWR5AgWOfwV6DZSAO+a4/qp+4vEGN/BgvO2kEYx90Aa1xiFgq4nWYB4ulatYD09GaWOwB4+ezU9TRdAzvEIlDIFsU5Ai52gJiEKhTxqI08J7oQia4QS0iTT5wDKbZs3OMIy73p0WbmSRzpVR7CPV+9SkZWbQR3tGzBbsg8mjnNptUjSJEbOyZWPw2eq9PcG7F99PWwfV0u0dSi+HiDoBRZ+XkbDpqHUn3MEW14BPaSRuAI5hDiTT0JHsOQ8d6Yxjy1YdJEDHuW4F6hu8Nbq7Q2P3254SqKo8ypTAnVDfzVgm5z/YVY0XoD+MyRO149wqVVnv2g456LeToxR+rNJVBsYDTFJP7Ahsw4KXJ6Vo3CO9w+nAc/TTdBPUA60w6SX4vimk2xO+oGuFQWSTYO1uw0qinPdGtydcwdgJE6Bq02eSrYQJSIBuCv3Em6AFliApdtF0YYmDqkqBuRK9ohjoH5tyq+uW14rMja/xoKIb/xoOQf28/IMT+AIUQE31/4/UTAAAAABJRU5ErkJggg==",
    "slider.horizontal.3": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAfBJREFUSA3tlMsrRGEYh8cluWSFclmMBSlkpWz9AS47KzXFQsrGQlE2w87SzkrWSmwslMSUjRC5hsLkshEKufP8dM7pzJnLOTNjOb96+m7v977n/c77fT5fRpkTSPIEspK0t5tnM2iHJsiFL9iDBaNPE62c6CnPM+NYjoA+uhQqIQBVsASetILVjQeusHmAfiiCQqNVwCe4BPm5hgGwpKOwa5vBu30iQb+ZtXJ4ttlU0P+GA1DmP3ABcZXPir7YC8pO2SiTsNFqPAj2/RFJpVM0eTiuhUYwi2af/jHEPSUvAf04UEFIjyCHqkhJ+1V4anV8mlebklT2syAHdnYZl0FKcmY4hJd6w9MnbQBaYRMUVEWyDFvwAm7SnmkIxTM8Y0FGQkZ3EPHTGS/CGph2bm0QW0vODPU/CoxVlfgGHMKOMacMO6ATVoy5RI0+xn5t/n52og01LPaAAkkqmnlY1SAVOTNMxof26jScVfrKnC5/TDkDqjKFF+kOjkEDKKiCHMEo6OqYirgqzoB6rvympUs7zPobTIEqWkF7oQSCIOkfrsOtBrEUZlLl7oaeML0mXaAqNmmjr4zuwfQxQd+SM8MWVqqt1cSdPpZ1jDPwAQraDcUwCZIyDIHe27RVh4c5OIFzOAVVsPlw0M0ocwL/cAK/+TeB3DXrMVkAAAAASUVORK5CYII=",
    "sparkles": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAahJREFUSA3tlcsrRUEcx+/1yiOSDVndhZ0k5bVEKXsbKwsLO1sLSfwJVv4EJVlayYY8wk4XWaA8NqLkVfL4fDlTYy7HPeOcjXzrc+Z5ft85M3NmUql/5c7AGFXFudXJ1BQSdgd6kwn/OeoAxSy8wiPMQRUkqnqiH8EIpJNw6iZogxN8mnKFr5nWJExDNJbCHrwEHVdI74J85KTghzdaae8Ae2DeZt95ldHQBjNwCzIYhUawf4d+yuXwa00R4RCeQTvScEF+EoxOyGiNY1MPkU7hHLrAnlbNggY0DJFUFNJ7mbYlOIZ1kIFRExmtf7OpyDcNM1SMfTgA20z1+nrJpB+lGJ4ZYlQ7cTRIDcKsbafTHmtR06gf35gp3YI6iFUZog3CKthmyutAOIMJaIES8FItby3CJbgmYeUH+m9DH+TI3upuo24EjVzrdQU1UAlp+ErXVGqAs7AAayBzb2lwOl3cL76nTpeyBpOI2on6BGZaxxNxcYLOB4Y6ZyNdwtrmPpKhpJPo5j2X58PXcCOIr38wknwNdVNoOrOR3Ojsa6gNswm7UQ3/fv83u/lgYIlDuK0AAAAASUVORK5CYII=",
    "stop.circle": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAlhJREFUSA3llk2ITlEYx180NpQyPoY0UzNlIURJQzEMGyslC0nZWlko2UnYW9hNUWKhzMTC7HwkCwuxkpKaISx8RT6mUMPv757/7dwzr/ve+3pXPPW75znnec7znK97z200/nWZVXGCC/DbDcOwCrrhJ7yBR3ADrsMU/JUspPcZ+ApKUMZH7CdhHrQlW+j1GpRkGm7BYdgIvdAHm+EY3AMPZgJ9LdSSA3h/AwW5CeuhlWzF4T6oz2fYBZVkG14/QB1PQ9V9xrXRBSOgvl+g5UyX4vQudDhB2a446SQB5pcFOYdRoxuHOjNLY2qmXl6tUi5x0OW0Pg+W1ZRPcq9M6adYnLS5+hLllSuh1J7egU+g2DrpBTlCTbMbK7RmlQ0U0yB7M3TAFDQVn979Nsy2Qrkz6NeiNqt9KPFquN3lXJRmCa8Ghx12jBNqGSV3s6IjT8da42hxwiWhMd0L+7ZTOpZjN+KE1rVHnRLHyrfDSZRA75+kJys68nQsxy7M8HFIMdiRVFmQTSGWYxcS3g5GXUOpvE0bkrqWLp9FZHMsxy4c9QEcn4LeqZXwAmLR7ZFvfmxAfwYPkrZ11B+C39EPif13dZSnRnupmbFGmw6JLmXFOlvWrx+jL9tDZY4tbKewK5m2Qn8HpbIXqz5juqLqJtXMjoOSfYchqCRH8fK38yL6igq9tO/6r1EyDfYg1BLN1Ms7hX4B9sAy0Ps7B3pBH+Yr4Ev7PfowtCXaUx0kz1aj/xNKeB78sqPOlPyTM9NUaBmgtg+2g34TF4EG4d9E/fdcBn87Uf9X+QXIL4weUoP3RwAAAABJRU5ErkJggg==",
    "stop.fill": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAMNJREFUSA1jYBgFoyFAYggwYlHPCxTjAGJscliUYxX6CxT9CsQ/0GXRDZUCKkgFYmMg5kFXTAL/FVDtViBeA8Tf8elbDpT8T0UcjM8ykNxnKloGcvhCkKHIgAmZA2RTEoxoRoG53OiC6Baiy1OdP2rhaJCSHAKjiYbkICOkYeQF6S9CQUKi/G909ehBeh5dAYX8c4T0mwMVHABiSqspUAU8F4gFgRgFoNf4IB9zAjELiirSOaC6EBSceGt70o0d1YElBADUeEikSzvCngAAAABJRU5ErkJggg==",
    "terminal": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAX1JREFUSA3tlbsvBUEUh6934ZFcDe1NJBqRKESiUSr8CyJR3obytjotpVroFSgUQkEioVGI0BAN8Yh4ROJxfb+bneRkxLI7W7G/5Ltn5szMmT1nZu8WCrnyCiSsQJ03v5V+EZrAH/Om/titMuMN7uDRzbZBu3COwQB0ugmBVhvtwQpcK1ajfiKVsRU4hOfIF2raCDAJ7TDnB7vEcQQlqIfmyKqdhgbW9cIZKIkv+sCzbLyjtFVePV2I1lh84wLYkuo8X90AdgpUkiXYglN4h6RSTGVbk0r1nSYYWACdrTIfhGDZDP1gyq4DdLUfIosJU9yG04Tuh01YhQsYB5XeST6N/1pxG+p27cAG3EMJRsAewz79zDacJ5jVFZ1FsBnKl0hxGfqBnnBs+86kfVuepGtTzf9fG75Qo+5UdYpfpK+Q3uOa7KXZxTMEs3AOVQiRbnMP9MG6C2Sv+DDOGdD71gJZ6ZhAFThQQLuhvvJ6oiKonYX0t3gLJ6B2rj9QgU/n4jsE1Cq5lwAAAABJRU5ErkJggg==",
    "wrench.and.screwdriver": "iVBORw0KGgoAAAANSUhEUgAAABwAAAAcCAYAAAByDd+UAAAAAXNSR0IArs4c6QAAAGxlWElmTU0AKgAAAAgABAEaAAUAAAABAAAAPgEbAAUAAAABAAAARgEoAAMAAAABAAIAAIdpAAQAAAABAAAATgAAAAAAAACQAAAAAQAAAJAAAAABAAKgAgAEAAAAAQAAABygAwAEAAAAAQAAABwAAAAADpcdpAAAAAlwSFlzAAAWJQAAFiUBSVIk8AAAAuNJREFUSA3tlG1ojlEYx58xy8uYIj5szEuxUtLkJY1YkuX1AzXKe7T5gCmZ2idJXmZtlDEffFgNTZNiE4WiiXwSVlqiERub0Yx52fz+2zk5z919b8/z8En+9bvPda5zzn2dl+ucUOi//vIOxAX8byj+GVAHbwL6WPcIjG0wDxKhHiqhGiLSAnq9hy7ogFwIkoKo7wsogYugcWcgaDE0/dZCzHY4C8mQD52QB16l4vgIJ2EATIEmKIOIgqXRsQ3s7FKwB8N2UNBd4Er9asH+/Cl2uVPHDK2ETTL8dALnE+gPCqQzvAo6F7+gr/BvASud3TmwE1iB/Q3ugK+K8D4Dbc9e2AMZUAN+QX/gXwRWMzFaQSvXRHT+1dAMvhqHtwUuQDwUgoLOhWugzLUr3YmtFSo7XSnoW9DKtsIGaIRAzaJFieANqmzUBCQbtAr7Xrcn/DOQqq6KVAFXuq1ePt6gR+mrmbrSlms3fsIBt8Gxs0y7u+1Oc7g5m6q70kFOcyb2JzgMy+EL1MBiGAvT4BBoWw9CxPIG1UCtVMmg+ylpqz9DLXyHLoOuyBqIWjao0v04KNg685fplFrpflPXVZoEo0095mIVIzXj1zDH/GUCZSPcgtNg7x5m7BrG0COgrboMo0CSXxO4DXpJdFZ/FFSzzYEmeAmrwdUlKnWg7SwC+6Kcwo56pUkMugFfoQB0p1zlUlGSpIGSQq/NMYg5qNJbZ5MOXqXg0Kp2OA3Z2N6gOtfd0OdqlZFK6yxQpu2D8WBVgfEQ+lmHKd2gS/HdBP0nz7QHFptp0Ww1s2LQoPMgaTKdkKGKj9biU/8lpq2Esh0mm7pvMR+vBuml0I/vwjIYAo+hEnrTBxp1/sMhAe6D3lrvjuDqkRoegH6e2uMKjaS8Du8g2fiCCt3XVngOehRKQW/tRAjUGFoUUHfrEbSBgmlLI5HGa4IKJNZDmPwySduhRJgKDVAOLRCNNtJZGV0VzaB/o+8vCUSvcC8z0CwAAAAASUVORK5CYII="
}

def sanitize(value):
    """SwiftBar 用竖线分隔参数，动态文本里不能出现竖线和换行。"""
    out = []
    for ch in str(value):
        if ch == "|":
            out.append("｜")
        elif ch in "\n\r\t":
            out.append(" ")
        elif ord(ch) < 32:
            out.append(" ")
        else:
            out.append(ch)
    # Leading hyphens would nest or split the menu, so remote names cannot fake structure.
    text = "".join(out).strip()
    return "‑" * (len(text) - len(text.lstrip("-"))) + text.lstrip("-")


def as_option(key, value):
    if isinstance(value, bool):
        return key + "=" + ("true" if value else "false")
    # SwiftBar 的属性不能跨物理行，否则 tooltip 内容会泄漏成灰色菜单项。
    text = " · ".join(part.strip() for part in str(value).replace("\r", "\n").split("\n") if part.strip())
    # Quoted too with a backslash or a single quote, which the line's reader would take as an escape or a quote.
    if text and not any(c in text for c in ' \t"\'\\'):
        return key + "=" + text
    return key + '="' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def item(text, level=0, **options):
    """一行菜单；level 决定层级（SwiftBar 用 -- 前缀表示子菜单）。"""
    # Native menu text uses semantic colors; the panel handles its own status colors.
    options.setdefault("color", None)
    options.setdefault("size", 12)
    if text and level == 0:
        options.pop("tooltip", None)
    if text and options.get("sfimage") in MENU_ICONS:
        options["templateimage"] = MENU_ICONS[options.pop("sfimage")]
        options.pop("sfsize", None)
        options.pop("width", None)
        options.pop("height", None)
    if text and options.get("sfimage"):
        options.setdefault("sfsize", 13)
    attrs = [as_option(key, value) for key, value in options.items() if value is not None and value is not False]
    line = "--" * level + sanitize(text)
    if attrs:
        line += " | " + " ".join(attrs)
    return line


def act(name, *args):
    options = {
        "bash": "/bin/bash", "terminal": "false", "refresh": "true",
        "param1": PLUGIN, "param2": "--action", "param3": name,
    }
    for index, value in enumerate(args, start=4):
        options["param" + str(index)] = value
    return options


def fmt_tokens(value):
    try:
        number = float(value)
    except (TypeError, ValueError):
        return "—"
    if number >= 1e9:
        return "%.2fB" % (number / 1e9)
    if number >= 1e6:
        return "%.2fM" % (number / 1e6)
    if number >= 1e3:
        return "%.1fk" % (number / 1e3)
    return str(int(number))


def summary_cost_value(summary):
    """兼容不同 OpenCodex 版本的费用字段名；不读取供应商余额。"""
    if not isinstance(summary, dict):
        return None
    for key in ("estimatedCostUsd", "costUsd", "totalCostUsd", "totalCost", "cost"):
        value = summary.get(key)
        if value is not None and value != "":
            return value
    return None


def brand_icon(key):
    """Menu options for a service's logo; a symbol stands in if the file is missing."""
    service=catalog.BY_KEY[key]
    if service.brand=='DeepSeek':raw,template=deepseek_logo_image(),False
    else:
        name,template=BRAND_LOGOS[service.brand]
        raw=memoized(('logo',name),lambda:read_logo(os.path.join(LOGO_DIR,name)))
    if raw:return {('templateimage' if template else 'image'):raw,'width':MENU_ICON_SIZE,'height':MENU_ICON_SIZE}
    return {'sfimage':'person.crop.circle' if service.category=='订阅' else 'creditcard'}


def logo_mark(size):
    """The logo's mark as a template image, which follows light and dark menus; the old symbol if the file is missing."""
    raw=memoized(('logo','starmeter-mark.svg'),lambda:read_logo(LOGO_MARK_FILE))
    return {'templateimage':raw,'width':size,'height':size} if raw else {'sfimage':'sparkles','sfsize':min(size,18)}


def module_icon(key):
    """Panel fields for a module's icon: an image (template when monochrome) or a system symbol."""
    if key in catalog.BY_KEY:
        options=brand_icon(key)
        if 'sfimage' in options:return {'symbol':options['sfimage']}
        return {'image':options.get('templateimage') or options['image'],'template':'templateimage' in options}
    raw=None;template=False
    if key=='deepseek-harness':raw=deepseek_logo_image()
    elif key in MODULE_LOGOS:
        name,template=MODULE_LOGOS[key]
        raw=memoized(('logo',name),lambda:read_logo(os.path.join(LOGO_DIR,name)))
    return {'image':raw,'template':template} if raw else {'symbol':MODULE_SYMBOLS.get(key,'square.grid.2x2')}


def read_logo(path):
    try:
        with open(path,'rb') as handle:raw=handle.read()
        return base64.b64encode(raw).decode('ascii') if raw else None
    except OSError:return None


def deepseek_logo_image():
    """返回 DeepSeek 官方蓝色标志的 Base64 图片，避免 emoji/SF Symbol 在悬停时消失。"""
    try:
        with open(DEEPSEEK_LOGO_FILE, "rb") as handle:
            raw = handle.read()
        return base64.b64encode(raw).decode("ascii") if raw else None
    except OSError:
        return None


def shorten(value, limit=42):
    text = sanitize(value)
    return text if len(text) <= limit else text[: limit - 1] + "…"


def pad_display(value, width):
    """按终端显示宽度补空格，让Komari服务器名与到期日整齐对齐。"""
    text = sanitize(value)
    display_width = sum(2 if unicodedata.east_asian_width(ch) in "WFA" else 1 for ch in text)
    return text + " " * max(0, width - display_width)


def komari_public_json(path, body=None):
    # System curl uses macOS TLS/proxy settings and enforces a total transfer deadline.
    command = [("curl.exe" if os.name=="nt" else "/usr/bin/curl"), "--disable", "--silent", "--show-error", "--fail",
               "--connect-timeout", "2", "--max-time", "5", "--max-filesize", "4194304",
               "--header", "Accept: application/json", KOMARI_BASE_URL + path]
    if body is not None:
        command.extend(["--header", "Content-Type: application/json", "--data-binary", json.dumps(body)])
    try:
        result = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=6, **swiftbar_runtime.quiet_subprocess())
        if result.returncode:
            return None, (0, "Komari 连接失败", None)
        payload = json.loads(result.stdout)
        if not isinstance(payload, dict) or payload.get("error") or payload.get("status") == "error":
            return None, (0, "Komari 接口暂不可用", None)
        return payload, None
    except (OSError, ValueError, subprocess.TimeoutExpired):
        return None, (0, "Komari 请求超时或数据异常", None)


def komari_snapshot_live():
    with ThreadPoolExecutor(max_workers=2) as pool:
        nodes_job = pool.submit(komari_public_json, "/api/nodes")
        status_job = pool.submit(komari_public_json, "/api/rpc2", {
            "jsonrpc": "2.0", "method": "common:getNodesLatestStatus", "params": {}, "id": 1,
        })
        nodes, nodes_error = nodes_job.result()
        latest, status_error = status_job.result()
    if nodes_error:
        raise ValueError("Komari 节点读取失败")
    rows = nodes.get("data")
    if not isinstance(rows, list):
        raise ValueError("Komari 节点格式异常")
    states = (latest or {}).get("result")
    status_valid = not status_error and isinstance(states, dict)
    states = states if status_valid else {}
    servers = []
    for row in rows:
        if not isinstance(row, dict) or not row.get("uuid") or row.get("hidden"):
            continue
        state = states.get(row["uuid"]) or {}
        if not isinstance(state, dict):
            state = {}
        server = {key: row.get(key) for key in ("uuid", "name", "weight", "expired_at")}
        server.update({key: state.get(key) for key in ("online", "cpu", "ram", "ram_total", "time")})
        # An omitted online flag is unknown, never silently offline.
        if not isinstance(server.get("online"), bool):
            server["online"] = None
        servers.append(server)
    return {"servers": servers, "statusAvailable": status_valid}


def cache_path(name):
    return os.path.join(CACHE_DIR, name + ".json")


def cache_day(name):
    zone = local_zone() if name.startswith(('range_usage_', PAYBACK_MONTH)) else None
    return datetime.now(zone).strftime('%Y-%m-%d')


def read_cache(name):
    try:
        with open(cache_path(name), encoding="utf-8") as handle:
            record = json.load(handle)
        if not isinstance(record, dict) or record.get("schema") != 1:
            return {}
        if record.get("connection") and record["connection"] != connection_fingerprint(name):return {}
        if not all(isinstance(record.get(k, 0), (int, float)) for k in ("fetchedAt", "retryAt")):
            return {}
        if record.get("payload") is not None and not isinstance(record["payload"], dict):
            return {}
        if (name.startswith(("usage_", "range_usage_")) or name == "claude_usage") and record.get("day") != cache_day(name):
            return {}
        if name.startswith(PAYBACK_MONTH) and 'fetchedAt' in record:
            zone = local_zone()
            if datetime.fromtimestamp(record['fetchedAt'], zone).strftime('%Y-%m') != datetime.now(zone).strftime('%Y-%m'):
                return {}
        return record
    except (OSError, ValueError, TypeError, OverflowError):
        return {}


def write_json_cache(path, payload):
    """原子替换，防止并发刷新读到半个 JSON；缓存只允许当前用户读取。"""
    temporary = None
    try:
        try:
            with open(path, encoding="utf-8") as current:
                if json.load(current) == payload:return
        except (OSError, ValueError):pass
        os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
        fd, temporary = tempfile.mkstemp(prefix=".cache-", dir=os.path.dirname(path))
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            json.dump(payload, handle, ensure_ascii=False)
        os.replace(temporary, path)
    except (OSError, ValueError, TypeError):
        pass
    finally:
        if temporary and os.path.exists(temporary):
            try:
                os.unlink(temporary)
            except OSError:
                pass


def cache_due(record, ttl):
    now = time.time()
    age = now - record.get("fetchedAt", 0)
    return now >= record.get("retryAt", 0) and (record.get("force") or not record.get("payload") or age < 0 or age >= ttl)


def cache_result(record, ttl):
    payload = record.get("payload")
    if not isinstance(payload, dict):
        return None, (0, record.get("error") or PENDING_READ, None)
    result = dict(payload)
    result["_fetchedAt"] = record.get("fetchedAt", 0)
    age = time.time() - result["_fetchedAt"]
    if record.get("error") or record.get("force") or age < 0 or age >= ttl:
        result["_stale"] = True
    else:
        result.pop("_stale", None)
    error = (0, record["error"], None) if record.get("error") else None
    return result, error


def cached_fetch(name, loader, ttl, retry=60):
    fingerprint=connection_fingerprint(name)
    record = read_cache(name)
    if not cache_due(record, ttl):
        return cache_result(record, ttl)
    day = cache_day(name)
    try:
        payload, error = loader()
    except Exception as exc:
        payload, error = None, (0, type(exc).__name__, None)
    if name.startswith(('range_usage_', PAYBACK_MONTH)) and day != cache_day(name):
        return cache_result({}, ttl)
    if not error and isinstance(payload, dict) and payload.get("error"):
        error = (0, str(payload["error"]), None)
    if not error and isinstance(payload, dict):
        record = {"schema": 1, "payload": payload, "fetchedAt": time.time(),
                  "day": day}
    else:
        record = dict(record)
        # Failed requests retry after a minute, retaining the last successful data.
        record.update(schema=1, error=str((error or (0, "数据格式异常", None))[1]),
                      retryAt=time.time() + retry, day=day)
    record["connection"]=fingerprint
    write_json_cache(cache_path(name), record)
    return cache_result(record, ttl)


def komari_snapshot():
    def load():
        if not KOMARI_BASE_URL:return {"servers":[],"statusAvailable":False,"configured":False},None
        payload = komari_snapshot_live()
        if not isinstance(payload, dict) or not isinstance(payload.get("servers"), list):
            return None, (0, "面板数据格式异常", None)
        return payload, None
    return cached_fetch("komari", load, EXTERNAL_TTLS["komari"])


# ---------------------------------------------------------------------------
# 与 opencodex 通信
# ---------------------------------------------------------------------------
def admin_token():
    for key in ("OPENCODEX_ADMIN_AUTH_TOKEN", "OCX_ADMIN_TOKEN"):
        value = os.environ.get(key)
        if value and value.strip():
            return value.strip()
    try:
        with open(TOKEN_FILE, "r", encoding="utf-8") as handle:
            return handle.read().strip() or None
    except OSError:
        return None


def request(path, method="GET", body=None, timeout=4.0, auth=True):
    """返回 (数据, 错误)；错误是 (状态码或 0, 说明, 响应体)。"""
    headers = {"Accept": "application/json"}
    payload = None
    if body is not None:
        payload = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    if auth:
        # The admin token only travels to this Mac or over HTTPS, never in clear text.
        parsed = urllib.parse.urlparse(BASE)
        if parsed.hostname not in ("127.0.0.1", "localhost", "::1") and parsed.scheme != "https":
            return None, (0, "管理令牌只发送到本机或 HTTPS 地址", None)
        token = admin_token()
        if token:
            headers["x-opencodex-api-key"] = token
    req = urllib.request.Request(BASE + path, data=payload, headers=headers, method=method)
    try:
        # Redirects are never followed: one to another host would carry the admin token with it.
        opener = (urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect)
                  if urllib.parse.urlparse(BASE).hostname in ("127.0.0.1", "localhost", "::1")
                  else urllib.request.build_opener(_NoRedirect))
        with opener.open(req, timeout=timeout) as response:
            raw = response.read()
            parsed = json.loads(raw.decode("utf-8")) if raw else {}
            if isinstance(parsed, dict) and parsed.get("error"):
                return None, (response.status, str(parsed["error"]), parsed)
            return parsed, None
    except urllib.error.HTTPError as error:
        parsed, message = None, None
        try:
            parsed = json.loads(error.read().decode("utf-8"))
            if isinstance(parsed, dict):
                message = parsed.get("error") or parsed.get("message")
                if isinstance(message, dict):
                    message = message.get("message") or json.dumps(message, ensure_ascii=False)
        except Exception:
            parsed = None
        finally:
            if error.fp is not None: error.close()
        return None, (error.code, message or str(error.reason), parsed)
    except urllib.error.URLError as error:
        return None, (0, str(getattr(error, "reason", error)), None)
    except Exception as error:  # 菜单永远要能渲染出来
        return None, (0, type(error).__name__, None)


def deepseek_balance_direct():
    """OpenCodex 会过滤负余额；必要时直接向 DeepSeek 查询并保留负数。The report; None when no DeepSeek key is set up to ask
    with; {'failed': why} when asking failed (said as such, not as 未配置)."""
    try:
        api_key = str(os.environ.get('DEEPSEEK_API_KEY') or '').strip()
        key_file = os.environ.get('DEEPSEEK_API_KEY_FILE')
        if not api_key and key_file:
            with open(os.path.expanduser(key_file), encoding='utf-8') as handle: api_key = handle.read().strip()
        if api_key:
            provider = {'baseUrl':'https://api.deepseek.com', 'apiKey':api_key}
        else:
            with open(CONFIG_FILE, "r", encoding="utf-8") as handle: config = json.load(handle)
            provider = (config.get("providers") or {}).get("deepseek") or {}
        base_url = str(provider.get("baseUrl") or "").rstrip("/")
        api_key = str(provider.get("apiKey") or "").strip()
    except Exception:
        return None
    if base_url not in ("https://api.deepseek.com", "https://api.deepseek.com/v1") or not api_key:
        return None
    req = urllib.request.Request(
        "https://api.deepseek.com/user/balance",
        headers={"Accept": "application/json", "Authorization": "Bearer " + api_key},
    )
    try:
        with urllib.request.build_opener(_NoRedirect).open(req, timeout=4.0) as response:
            body = json.loads(response.read().decode("utf-8"))
    except urllib.error.HTTPError as error:
        if error.fp is not None: error.close()
        return {'failed': 'DeepSeek 余额查询失败（HTTP %d）' % error.code}
    except Exception:
        return {'failed': 'DeepSeek 余额查询失败'}
    return deepseek_balance_report(body) or {'failed': 'DeepSeek 余额查询失败'}


def deepseek_balance_report(body):
    """DeepSeek's /user/balance answer as a provider report: the balance in its currency, negative when it owes."""
    infos = body.get("balance_infos") if isinstance(body, dict) else None
    if not isinstance(infos, list):
        return None
    rows = [row for row in infos if isinstance(row, dict)]
    def row_balance(row):
        values = {}
        for key in ("total_balance", "granted_balance", "topped_up_balance"):
            try:
                # A negative total is kept: an account in debt says so (OpenCodex drops it, which is why this asks).
                value = float(row.get(key))
                if math.isfinite(value):
                    values[key] = value
            except (TypeError, ValueError):
                pass
        # total_balance 是首选；若上游暂时只填了拆分字段，则取实际可用的最大值。
        if values.get("total_balance", 0) > 0:
            return values["total_balance"]
        positive = [value for value in values.values() if value > 0]
        if positive:
            return max(positive)
        return values.get("total_balance")
    funded = [row for row in rows if (row_balance(row) or 0) > 0]
    usd = next((row for row in rows if str(row.get("currency")).upper() == "USD"), None)
    cny = next((row for row in rows if str(row.get("currency")).upper() == "CNY"), None)
    # USD 有实际余额时仍优先 USD；CNY 充值账户则跳过空的 USD 行。
    preferred = (usd if usd in funded else None) or (funded[0] if funded else None) or usd or cny or (rows[0] if rows else None)
    if not preferred:
        return None
    balance = row_balance(preferred)
    if balance is None:
        return None
    currency = str(preferred.get("currency") or "").upper()
    symbol = {"CNY": "¥", "USD": "$", "EUR": "€", "GBP": "£"}.get(currency, currency + " ")
    now_ms = int(datetime.now().timestamp() * 1000)
    return {
        "generatedAt": now_ms,
        "reports": [{
            "provider": "deepseek",
            "label": "DeepSeek",
            "source": "swiftbar:direct-balance",
            "quota": {
                "customWindows": [{"label": "API balance (%s%.2f)" % (symbol, balance), "percent": 0}],
                "updatedAt": now_ms,
            },
        }],
    }


def report_balance_value(report):
    """从 provider quota 的展示标签提取余额，用于判断上游是否仍返回错误的 $0。"""
    quota = (report or {}).get("quota") or {}
    for window in quota.get("customWindows") or []:
        label = str((window or {}).get("label") or "")
        match = re.search(r"([¥$€£])\s*(-?[0-9][0-9,]*(?:\.[0-9]+)?)", label)
        if match:
            try:
                return float(match.group(2).replace(",", ""))
            except ValueError:
                pass
    return None


def provider_quotas_cached():
    def load():
        if os.environ.get('DEEPSEEK_API_KEY') or os.environ.get('DEEPSEEK_API_KEY_FILE') or not ocx_configured():
            direct = deepseek_balance_direct()
            if direct and direct.get('failed'):return None, (0, direct['failed'], None)
            return (direct, None) if direct else (None, (0, '未配置 DeepSeek API 凭据', None))
        payload, error = request("/api/provider-quotas", timeout=4.0)
        reports = list(payload.get("reports") or []) if isinstance(payload, dict) else []
        existing = next((row for row in reports if isinstance(row, dict) and
                         str(row.get("provider", "")).lower() == "deepseek"), None)
        value = report_balance_value(existing)
        # Only call DeepSeek when the proxy has no usable balance, including a negative balance.
        if value is None or value == 0:
            direct = deepseek_balance_direct()
            if direct and not direct.get('failed'):
                reports = [row for row in reports if isinstance(row, dict) and
                           str(row.get("provider", "")).lower() != "deepseek"] + direct["reports"]
                error = None
        if error:
            return None, error
        if not isinstance(payload, dict) and not reports:
            return None, (0, "余额暂不可用", None)
        # Keep only display fields; no API credentials or provider configuration are cached.
        return {"reports": [{k: row[k] for k in ("provider", "label", "source", "quota") if k in row}
                            for row in reports if isinstance(row, dict)]}, None
    return cached_fetch("provider_quotas", load, EXTERNAL_TTLS["provider_quotas"])


def update_status_cached(current_version=""):
    def load():
        payload, error = request("/api/update/check", timeout=4.0)
        if error:
            return None, error
        return payload, None
    return cached_fetch("badge", load, EXTERNAL_TTLS["badge"])


# Local usage only: no prompt, response, credential, or project contents are retained.
# Price source verified 2026-11-10: https://platform.claude.com/docs/en/about-claude/pricing
CLAUDE_PRICES = {
    'claude-fable-5-2': (8,40,10,16,.20),
    'claude-fable-5-1': (10,50,12.5,20,.25),
    'claude-fable-5': (10,50,12.5,20,1),
    'claude-haiku-5-5': (.1,.5,.125,.2,.01),
    'claude-opus-5-5': (4,20,5,8,.20),
    'claude-sonnet-5-5': (2,10,2.5,4,.10),
    'claude-opus-5': (5,25,6.25,10,.5),
    'claude-opus-4-8': (5,25,6.25,10,.5),
    'claude-opus-4-7': (5,25,6.25,10,.5),
    'claude-opus-4-6': (5,25,6.25,10,.5),
    'claude-opus-4-5': (5,25,6.25,10,.5),
    'claude-sonnet-5': (2,10,2.5,4,.2),
    'claude-sonnet-4-6': (3,15,3.75,6,.3),
    'claude-sonnet-4-5': (3,15,3.75,6,.3),
    'claude-haiku-4-5': (1,5,1.25,2,.1),
}

def claude_price(model, metrics, speed='standard', geo='global', tier='standard'):
    match = next((key for key in sorted(CLAUDE_PRICES, key=len, reverse=True)
                  if model == key or model.startswith(key + '-20')), None)
    if not match:
        return None
    factor = 1.1 if geo in ('us','us-only') else 1
    if match == 'claude-haiku-5-5' and sum(metrics[i] for i in (0,2,3,4)) > 100000: factor *= 5
    if tier == 'batch': factor *= .5
    if speed == 'fast':
        if match not in ('claude-fable-5-2','claude-opus-5-5','claude-opus-5','claude-opus-4-8'): return None
        factor *= 2
    return sum(value*price for value,price in zip(metrics,CLAUDE_PRICES[match]))*factor/1e6


def claude_usage_live(root=None, db_path=None, now=None, range_key="today", carriers=None):
    root=root or source_path('claude')
    # The desktop App, VS Code, JetBrains and terminal sessions share these transcripts; all of them count.
    paths,_=claude_desktop.transcript_files(root,HOME)
    archive=usage_archive('claude',root)
    if not paths and not (archive and os.path.isfile(archive)):return {'error':'未找到 Claude 用量记录'},None
    return claude_usage_records(root,db_path,now,range_key,paths,None,carriers,archive)


def usage_archive(source, root):
    """Where a source's records live on after its tool cleans them up, while 保留已清理记录的用量 is on."""
    if not root or not view_settings()['keepCleanedUsage']:return None
    folder=hashlib.sha256(os.path.realpath(os.path.expanduser(str(root))).encode()).hexdigest()[:12]
    return str(usage_archive_store.location(STATE_DIR,source,folder))


def claude_usage_records(root, db_path=None, now=None, range_key="today", files=None, allowed_sessions=None, carriers=None, archive=None):
    from pathlib import Path
    root=Path(root)
    # Claude Code alone needs no desktop App folder: the transcripts are passed in.
    if files is None and not root.is_dir():return None,(0,'未找到 Claude 用量记录',None)
    now=now or datetime.now(local_zone());zone=now.tzinfo
    start,end=range_bounds(range_key,now)
    db_path=db_path or os.path.join(CACHE_DIR,'claude-app-usage-v6-'+hashlib.sha256(str(root.resolve()).encode()).hexdigest()[:12]+'.sqlite3')
    events,failures=claude_records.read_events(files if files is not None else root.rglob('*.jsonl'),db_path,allowed_sessions,start,end,archive)
    events=[row for row in events if start<=row['ts']<=end]
    def tally(rows):
        days={};hours={};models={};projects={};sessions=set();first_activity=None
        def empty():return dict(totalTokens=0,inputTokens=0,outputTokens=0,cacheReadInputTokens=0,cacheCreationInputTokens=0,requests=0,estimatedCostUsd=0,unpricedRequests=0,recordedCostRequests=0)
        summary=empty()
        for row in rows:
            stamp=row['ts']
            i,o,w5,w1,r=row['metrics'];model=row['model']
            cost=row['cost'] if row['cost'] is not None else claude_price(model,row['metrics'],row['speed'] or 'standard',row['geo'],row['tier'])
            first_activity=stamp if first_activity is None else min(first_activity,stamp)
            day=datetime.fromtimestamp(stamp,zone).date().isoformat();sessions.add(row['session'])
            targets=[summary,models.setdefault(model,empty()),projects.setdefault(row.get('project') or '',empty()),days.setdefault(day,empty())]
            if range_key in HOURLY_RANGES:targets.append(hours.setdefault(int(stamp//3600)*3600,empty()))
            for target in targets:
                target['totalTokens']+=i+o+w5+w1+r;target['inputTokens']+=i+w5+w1+r
                target['outputTokens']+=o;target['cacheReadInputTokens']+=r;target['cacheCreationInputTokens']+=w5+w1;target['requests']+=1
                if cost is None:target['unpricedRequests']+=1
                else:target['estimatedCostUsd']+=cost
                if row['cost'] is not None:target['recordedCostRequests']+=1
        summary['sessions']=len(sessions);summary['coverageRatio']=(summary['requests']-summary['unpricedRequests'])/max(1,summary['requests'])
        return {'summary':summary,'models':[dict(v,model=k) for k,v in models.items()],'projects':[dict(v,project=k) for k,v in projects.items()],
                'days':[dict(v,date=k) for k,v in sorted(days.items())],
                'hours':[dict(v,timestamp=k) for k,v in sorted(hours.items())],
                'firstActivityAt':first_activity}
    result=dict(tally(events),source='Claude App 与 Claude Code',pricingDate='2026-11-10',day=now.date().isoformat())
    if carriers:
        # Requests a gateway such as Magpie also logged count once in Summary, from the gateway.
        view=lambda row:{'input':row['metrics'][0],'output':row['metrics'][1],'writes':row['metrics'][2]+row['metrics'][3],'cached':row['metrics'][4],'timestamp':row['ts']}
        result.update(sources.summary_parts(*sources.split_carried(events,carriers,view=view),tally))
    if failures:result.update(partial=True,warning='部分记录无法读取')
    return result,None


# Official feeds verified against the installed apps and their vendors' own updaters, product by product (an app and its
# CLI apart: update_channels.PRODUCTS). Only public version metadata is fetched; no account credentials or device IDs.
UPDATE_LINKS={'opencodex':RELEASES_URL,**{p['id']:p['link'] for p in update_channels.PRODUCTS}}
UPDATE_NAMES={'opencodex':'OpenCodex',**{p['id']:p['name'] for p in update_channels.PRODUCTS}}
# Desktop apps that update themselves: when installed, their rows open the app instead of a download page.
UPDATE_APPS={p['id']:p['apps'] for p in update_channels.PRODUCTS if p['apps']}


def manual_reason(key):
    """Why a product has no version check: its vendor publishes none, or (an app off macOS) its version isn't read."""
    product=update_channels.product(key)
    if not product:return None
    if product['manual']:return product['manual']
    if product['kind']=='app' and sys.platform!='darwin' and not product['commands']:return update_channels.APP_ELSEWHERE
    return None


def product_app(product):
    return next((path for path in map(installed_app_path,product['apps']) if path),None)


def product_binary(product):
    return next((path for path in map(shutil.which,product['commands']) if path),None)


def product_installed(product):
    return bool(product_app(product) or product_binary(product))


def product_app_info(product):
    return next((info for info in map(app_info,product['apps']) if info),{})


def selected_update_ids():
    """Product by product: a tool's main products always, its other apps and CLIs where installed; a configured
    OpenCodex also includes ChatGPT and Codex without changing homepage selections."""
    visible=set(view_settings()['visible'])
    if ocx_configured() or 'opencodex' in visible:visible.add('codex')
    result=[]
    for key in preferences.USAGE:
        if key not in visible:continue
        if key=='opencodex':result.append(key);continue
        result+=[p['id'] for p in update_channels.products_of(key) if p['always'] or product_installed(p)]
    return result

def live_app_update_ids():
    return [key for key in selected_update_ids() if key!='opencodex' and not manual_reason(key)]


release_version=update_channels.release_version

def newer_release(latest,current):
    return update_channels.release_order(latest,current)==1

def app_info(name):
    return memoized(('app',name),lambda:installed_app_info(name))


def update_app_path(key):
    return next((path for path in map(installed_app_path,UPDATE_APPS.get(key,())) if path),None)


def installed_app_path(name):
    if DESKTOP is not None:return None
    for base in ['/Applications', os.path.join(HOME,'Applications')]:
        path=os.path.join(base,name+'.app')
        if os.path.isdir(path):return path
    return None


def installed_app_info(name):
    for base in ['/Applications', os.path.join(HOME,'Applications')]:
        try:
            with open(os.path.join(base,name+'.app','Contents','Info.plist'),'rb') as handle:
                value=plistlib.load(handle)
            return {key:str(value.get(key) or '') for key in ['CFBundleShortVersionString','CFBundleVersion','CFBundleIdentifier']}
        except (OSError,ValueError):pass
    return {}

class UpdateCheckError(Exception):
    """Why a version source could not be read: its host and the failure, never the request."""


def connection_problem(error):
    reason=getattr(error,'reason',error);text=str(reason)
    if isinstance(reason,ssl.SSLCertVerificationError) or 'CERTIFICATE_VERIFY_FAILED' in text:return '证书验证失败（Python 缺少根证书）'
    if isinstance(reason,(TimeoutError,socket.timeout)) or 'timed out' in text:return '连接超时（检查网络或代理）'
    if isinstance(reason,socket.gaierror):return '域名无法解析（检查网络或代理）'
    if isinstance(reason,ConnectionRefusedError):return '连接被拒绝（检查代理）'
    return '无法连接（检查网络或代理）'


def open_public(request, timeout):
    """Public downloads use only the status on failure. urlopen raises before entering the caller's with block."""
    try:
        return urllib.request.urlopen(request, timeout=timeout)
    except urllib.error.HTTPError as error:
        # Python 3.9 can't close an HTTPError that carries no response body.
        if error.fp is not None: error.close()
        raise


def release_body(url):
    host=urllib.parse.urlsplit(url).hostname or ''
    req=urllib.request.Request(url,headers={'User-Agent':'Mozilla/5.0 OpenCodex-SwiftBar/4.8','Accept':'application/json, application/xml, text/plain'})
    try:
        with open_public(req, timeout=8) as response:
            body=response.read(1024*1024+1)
    except urllib.error.HTTPError as error:
        raise UpdateCheckError('%s 返回 HTTP %d'%(host,error.code)) from None
    except (urllib.error.URLError,OSError) as error:raise UpdateCheckError(host+' '+connection_problem(error)) from None
    if len(body)>1024*1024:raise ValueError('release metadata too large')
    return body

def sparkle_release(body):
    ns='{http://www.andymatuschak.org/xml-namespaces/sparkle}'
    candidates=[]
    for entry in ET.fromstring(body).findall('./channel/item'):
        version=entry.findtext(ns+'shortVersionString')
        build=entry.findtext(ns+'version')
        minimum=entry.findtext(ns+'minimumSystemVersion')
        arch=entry.findtext(ns+'hardwareRequirements')
        if minimum and release_version(minimum)>release_version(platform.mac_ver()[0]):continue
        if arch and platform.machine() not in arch.split(','):continue
        if entry.findtext(ns+'channel') not in (None,'','stable','release'):continue
        enclosure=entry.find('enclosure')
        if enclosure is not None:
            version=version or enclosure.get(ns+'shortVersionString')
            build=build or enclosure.get(ns+'version')
        if release_version(version) and release_version(build):candidates.append((version,build))
    return max(candidates,key=lambda row:release_version(row[1])) if candidates else (None,None)

def apply_chatgpt_release(row,info):
    """A client-specific rollout or download takes precedence over anonymous metadata."""
    if info.get('CFBundleIdentifier')!='com.openai.codex':return row
    current=info.get('CFBundleShortVersionString');installed=info.get('CFBundleVersion')
    row.update(current=current,currentBuild=installed)
    local=desktop_updates.chatgpt_release(HOME,info['CFBundleIdentifier'],sparkle_release)
    if local and newer_release(local['build'],installed):
        if not row.get('build') or not newer_release(row['build'],local['build']):
            row.update(local,available=True,status='有新版本',checkedAt=time.time())
            row['channel']='已下载' if local['releaseSource']=='client-download' else '客户端更新源'
    elif row.get('releaseSource') in ('client-feed','client-download'):
        # The app was updated or its staged download disappeared. Don't retain an old alert.
        row.update(available=False,status='等待检查')
        for key in ('latest','build','releaseSource','channel'):row.pop(key,None)
    if row.get('releaseSource')=='public':
        row['available']=newer_release(row.get('build'),installed)
        if '失败' not in row.get('status',''):
            row['status']='有新版本' if row['available'] else '公开渠道暂无更新'
    return row

def installed_version(binary):
    run=subprocess.run(swiftbar_runtime.cli_args(binary,'--version'),capture_output=True,text=True,encoding='utf-8',errors='replace',timeout=4,check=True,**swiftbar_runtime.quiet_subprocess())
    match=re.search(r'\b(\d+(?:\.\d+){1,4}(?:[-+][a-zA-Z0-9.-]+)?)\b',run.stdout)
    return match[1] if match else ''


def settle_update(key,row):
    if release_version(row.get('current')) is None or release_version(row.get('latest')) is None:raise ValueError('invalid version')
    row['available']=update_channels.available(key,row['latest'],row['current'])
    row['status']='有新版本' if row['available'] else '已是最新'
    return row


def cli_update_probe(product,row):
    """A CLI: its own --version, its channel, that channel's newest version and the command that updates it."""
    binary=product_binary(product)
    if not binary:row['status']='未安装';return row
    row['current']=installed_version(binary)
    channel=update_channels.cli_channel(product['id'],binary);row['channel']=channel['channel']
    if not channel.get('releaseURL'):row.update(status='更新渠道待确认',available=False);return row
    row['latest']=update_channels.latest_version(channel['channelId'],release_body(channel['releaseURL']))
    plan=update_channels.update_plan(product['id'],binary,channel)
    if plan:row['command']=update_channels.plan_text(plan)
    return settle_update(product['id'],row)


def app_feed_probe(product,row):
    """An app other than Claude and ChatGPT against its vendor's feed; Antigravity IDE by the commit it was built from."""
    info=product_app_info(product)
    if info:row['current']=info['CFBundleShortVersionString']
    else:
        binary=product_binary(product)
        if not binary:row['status']='未安装';return row
        row['current']=installed_version(binary)
    source=update_channels.app_source(product['id'],app=product_app(product))
    if not source:row.update(status='更新渠道待确认',available=False);return row
    kind,url=source
    body=release_body(url)
    if kind=='ide-feed':
        found=update_channels.ide_release(body)
        if not found:raise ValueError('no release')
        row.update(latest=found[0],latestCommit=found[1])
        app=product_app(product);installed=update_channels.app_commit(app) if app else None
        if installed:
            row['available']=installed!=found[1];row['status']='有新版本' if row['available'] else '已是最新'
            return row
    else:row['latest']=update_channels.latest_version(kind,body)
    return settle_update(product['id'],row)


def app_update_probe(key):
    product=update_channels.product(key)
    row={'id':key,'name':UPDATE_NAMES[key],'href':UPDATE_LINKS[key],'checkedAt':time.time()}
    try:
        if product['kind']=='cli':return cli_update_probe(product,row)
        if key not in ('claude','chatgpt'):return app_feed_probe(product,row)
        info=product_app_info(product)
        if not info:row['status']='未安装';return row
        row['current']=info['CFBundleShortVersionString']
        # A constant anonymous checker ID meets the public feed schema without sending a device ID.
        ident=str(uuid.uuid5(uuid.NAMESPACE_URL,'opencodex-swiftbar-update-check'))
        if key=='claude':
            query=urllib.parse.urlencode({'device_id':ident,'version':row['current'],'os_version':platform.mac_ver()[0]})
            raw=release_body('https://api.anthropic.com/api/desktop/darwin/universal/squirrel/update?'+query)
            row['latest']=json.loads(raw)['currentRelease'] if raw else row['current']
        else:
            if info['CFBundleIdentifier']!='com.openai.codex':
                row['status']='更新渠道待确认';return row
            query=urllib.parse.urlencode({'installation_id':ident,'arch':platform.machine(),'app_version':row['current'],
                'beta':'false','os-version':platform.mac_ver()[0],'plan_type':'unknown'})
            latest,build=sparkle_release(release_body('https://updates.oaistatic.com/codex/app/appcast?'+query))
            if not latest or not build:raise ValueError('no compatible release')
            row.update(latest=latest,build=build,currentBuild=info['CFBundleVersion'],releaseSource='public')
        if release_version(row.get('latest')) is None or release_version(row.get('current')) is None:raise ValueError('invalid version')
        row['available']=newer_release(row['latest'],row['current'])
        if row.get('build'):row['available']=newer_release(row['build'],row['currentBuild'])
        row['status']='有新版本' if row['available'] else '已是最新'
    except Exception as error:
        # The reason is shown under the row: it is what tells a missing certificate from a blocked network.
        reason=str(error) if isinstance(error,UpdateCheckError) else '读取本机版本失败' if isinstance(error,subprocess.SubprocessError) else '版本信息无法识别'
        row.update(status='检查失败，稍后重试',available=False,reason=reason)
    if key=='chatgpt':row=apply_chatgpt_release(row,app_info('ChatGPT'))
    return row

def app_updates_cached():
    if not module_enabled('updates'):return {'apps':[]},None
    selected=live_app_update_ids()
    if not selected:return {'apps':[]},None
    def probe(key):
        # Preferences can change while another endpoint is still in flight.
        if not module_enabled('updates') or key not in live_app_update_ids():return None
        return app_update_probe(key)
    def load():
        with ThreadPoolExecutor(max_workers=min(3,len(selected))) as pool:
            rows=[row for row in pool.map(probe,selected) if row is not None]
        return {'apps':rows},None
    result,error=cached_fetch('app_updates',load,EXTERNAL_TTLS['app_updates'])
    if any('失败' in row.get('status','') for row in (result or {}).get('apps',[])):
        record=read_cache('app_updates')
        if app_update_back_off(record,time.time()):write_json_cache(cache_path('app_updates'),record)
    return result,error


def app_update_back_off(record,now):
    """A failed check is tried again in ten minutes, the wait set once (not again at each call finding the same
    failed reading kept, which pushed the retry back for as long as the panel kept asking)."""
    try:
        if float(record.get('retryAt') or 0)>now:return False
    except (TypeError,ValueError):pass
    record.update(force=True,retryAt=now+600);return True


def auto_update_path():
    return os.path.join(STATE_DIR,'auto-update.json')

def auto_update_state():
    try:
        with open(auto_update_path()) as handle:state=json.load(handle)
        return state if isinstance(state,dict) and state.get('schema')==1 else {}
    except (OSError,ValueError):return {}

def auto_update_opencodex():
    """Use OpenCodex's stable-channel installer; never install the other apps.

    Persist intent before POST. An ambiguous response is reconciled with the job
    and health endpoints, rather than submitting a second install request.
    """
    path=auto_update_path();now=time.time()
    try:
        os.makedirs(os.path.dirname(path),mode=0o700,exist_ok=True)
        with open(path+'.lock','a') as lock:
            try:fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
            except BlockingIOError:return
            state=auto_update_state()
            def save(**values):
                state.update(schema=1,checkedAt=now,**values);write_json_cache(path,state)
                if auto_update_state()!=state:raise OSError("Cannot persist auto-update state")
            def finish(ok,message):
                save(status='succeeded' if ok else 'failed',message=message,retryAt=0 if ok else now+3600)
                notice_key=str(state.get('target'))+('::success' if ok else '::failure')
                # Every notice is titled Starmeter, so the body names the program it updated.
                if module_enabled('opencodex') and state.get('noticeKey')!=notice_key:
                    notify('OpenCodex '+message,subtitle='OpenCodex 自动更新');save(noticeKey=notice_key)
                invalidate_caches(['badge'])
            active=state.get('status')=='running'
            record=read_cache('badge');badge=record.get('payload') or {}
            if not active:
                if not module_enabled('opencodex'):return
                if now-state.get('checkedAt',0)<30:return
                if now-record.get('fetchedAt',0)>EXTERNAL_TTLS['badge'] or not badge.get('updateAvailable'):return
                if not newer_release(badge.get('latestVersion'),badge.get('currentVersion')):return
                if state.get('target')==badge.get('latestVersion') and now<state.get('retryAt',0):return
            health,error=request('/healthz',auth=False,timeout=3)
            current=(health or {}).get('version')
            if active:
                target=state.get('target')
                route='/api/update/status'+('?jobId='+urllib.parse.quote(state['jobId']) if state.get('jobId') else '')
                result,job_error=request(route,timeout=5);job=(result or {}).get('job') or {}
                matched=job.get('latestVersion')==target
                installed=bool(current and target and not newer_release(target,current))
                if installed:
                    healthy_since=state.get('healthySince') or now
                    if (matched and job.get('status')=='succeeded') or now-healthy_since>=15:
                        finish(True,'已自动更新至 '+current);return
                    save(healthySince=healthy_since,message='新版本已启动，正在确认运行状态');return
                if matched and job.get('status')=='failed':
                    finish(False,'自动更新未完成，1 小时后重试');return
                if now-state.get('startedAt',now)>1800:
                    finish(False,'更新结果暂未确认，1 小时后重新检查');return
                save(healthySince=0,message='正在重启并确认版本' if job.get('status')=='restarting' else '正在自动更新')
                return
            if error or not current:return
            target=badge.get('latestVersion')
            if not newer_release(target,current):return
            if badge.get('canUpdate') is not True:
                save(target=target,status='blocked',message='此安装方式需手动更新',retryAt=now+3600);return
            result,job_error=request('/api/update/status',timeout=5);job=(result or {}).get('job') or {}
            if job_error and job_error[0]!=404:return
            if job.get('status') in ('running','restarting'):
                # Track an existing installer, including an update started outside this plugin.
                save(target=job.get('latestVersion') or target,status='running',jobId=job.get('id'),startedAt=now,healthySince=0,message='正在自动更新')
                return
            if not module_enabled('opencodex'):return
            save(target=target,previous=current,status='running',startedAt=now,healthySince=0,jobId=None,message='正在自动更新')
            result,error=request('/api/update/run',method='POST',body={'tag':'latest','restart':True},timeout=30)
            job=(result or {}).get('job') or {}
            if job.get('id'):save(jobId=job['id'],target=job.get('latestVersion') or target)
            elif error:
                # A timeout may mean the proxy is already restarting. Keep the intent
                # and inspect status next tick; an explicit HTTP rejection can back off.
                if isinstance(error[0],int) and 400<=error[0]<500:
                    finish(False,'自动更新暂未启动，1 小时后重试')
                else:save(message='正在确认更新任务')
    except OSError:return


def update_rows(data):
    payload=data.get('app_updates') or (read_cache('app_updates').get('payload') or {})
    selected=selected_update_ids()
    rows=[dict(row) for row in payload.get('apps',[]) if isinstance(row,dict) and row.get('id') in selected]
    badge=data.get('badge') or (read_cache('badge').get('payload') or {})
    current=(data.get('healthz') or {}).get('version') or badge.get('currentVersion')
    oc={'id':'opencodex','name':'OpenCodex','href':RELEASES_URL,'current':current,'latest':badge.get('latestVersion'),
        'checkedAt':read_cache('badge').get('fetchedAt',0)}
    oc['available']=bool(badge.get('updateAvailable')) and newer_release(oc['latest'],current)
    oc['status']='有新版本' if oc['available'] else ('已是最新' if current and oc['latest'] else '等待检查')
    state=auto_update_state()
    oc['automatic']=DESKTOP is None or DESKTOP.local_proxy(BASE)
    if not oc['automatic']:pass
    elif state.get('status')=='running' or (oc['available'] and state.get('target')==oc['latest']):
        oc['status']=state.get('message') or '等待自动更新'
        oc['needsAttention']=state.get('status') in ('failed','blocked')
    elif oc['available']:oc['status']='等待自动更新'
    else:oc['status']='自动更新已开启 · '+oc['status']
    # Re-read lightweight local app versions so an update immediately clears stale alerts.
    for row in rows:
        product=update_channels.product(row['id'])
        if not product or product['kind']!='app' or manual_reason(row['id']):continue
        info=product_app_info(product)
        if not info:continue
        row['current']=info['CFBundleShortVersionString']
        installed=None
        if row['id']=='antigravity-ide':
            app=product_app(product);installed=update_channels.app_commit(app) if app else None
        if row.get('latestCommit') and installed:
            row['available']=row['latestCommit']!=installed
            if '失败' not in row.get('status',''):row['status']='有新版本' if row['available'] else '已是最新'
        elif row.get('latest'):
            row['available']=update_channels.available(row['id'],row['latest'],row['current'])
            if row.get('build'):row['available']=newer_release(row['build'],info['CFBundleVersion'])
            if '失败' not in row.get('status',''):row['status']='有新版本' if row['available'] else '已是最新'
        if row['id']=='chatgpt':apply_chatgpt_release(row,info)
    existing={row['id'] for row in rows}
    rows += [{'id':key,'name':UPDATE_NAMES[key],'href':UPDATE_LINKS[key],'status':'等待检查','available':False}
             for key in selected if key!='opencodex' and key not in existing]
    for row in rows:
        product=update_channels.product(row['id'])
        app=update_app_path(row['id'])
        # An app that updates itself is opened by its row; Magpie's has no updater, so its row opens the release.
        if app and product and product['updatesItself']:row.update(href='file://'+urllib.parse.quote(app),app=True)
        note=manual_reason(row['id'])
        if note:
            # No version is published for it: the row says why, beside the version installed.
            info=product_app_info(product) if product else {}
            if info.get('CFBundleShortVersionString'):row['current']=info['CFBundleShortVersionString']
            row.update(status='在 App 内检查更新' if app else '在官网查看更新',available=False,manual=True,note=note)
    by_id={row['id']:row for row in [oc]+rows}
    return [by_id[key] for key in selected]

def send_update_notification(rows):
    body='；'.join(row['name']+' '+row['latest'] for row in rows)
    if MAC_APP:return post_notice('应用有新版本',body)
    if DESKTOP is not None:return DESKTOP.notice('应用有新版本',body)
    url='swiftbar://notify?'+urllib.parse.urlencode({'plugin':SWIFTBAR_NAME,'title':'应用有新版本',
         'body':body,'subtitle':'打开星星 → 工具更新查看','silent':'true',
         'href':'swiftbar://refreshplugin?name='+urllib.parse.quote(SWIFTBAR_NAME)})
    try:return subprocess.run(['/usr/bin/open','-g',url],capture_output=True,timeout=5).returncode==0
    except (OSError,subprocess.TimeoutExpired):return False

def notify_app_updates(rows):
    if not module_enabled('updates'):return
    selected=set(selected_update_ids())
    rows=[row for row in rows if row.get('id') in selected]
    if not rows:return
    path=os.path.join(STATE_DIR,'updates-notified.json')
    try:
        os.makedirs(STATE_DIR,mode=0o700,exist_ok=True)
        with open(os.path.join(STATE_DIR,'updates.lock'),'a') as lock:
            fcntl.flock(lock,fcntl.LOCK_EX)
            try:
                with open(path) as handle:seen=json.load(handle)
                if not isinstance(seen,dict):seen={}
            except (OSError,ValueError):seen={}
            seen={key:([value] if isinstance(value,str) else value) for key,value in seen.items() if isinstance(value,(str,list))}
            fresh=[r for r in rows if r.get('id')!='opencodex' and r.get('available') and r.get('latest') and
                   time.time()-r.get('checkedAt',0)<EXTERNAL_TTLS['app_updates'] and
                   (r.get('build') or r['latest']) not in seen.get(r['id'],[])]
            if fresh and send_update_notification(fresh):
                for row in fresh:seen.setdefault(row['id'],[]).append(row.get('build') or row['latest'])
                write_json_cache(path,seen)
    except OSError:pass

def update_attention_count(rows):
    return sum(bool(r.get('needsAttention') if r.get('automatic') else r.get('available')) for r in rows)

# Status lights shared by every panel row: new (accent), ok (green), issue (orange), unknown (hollow).
STATUS_LIGHTS = ('new', 'ok', 'issue', 'unknown')
# Separates a homepage value's shorter forms; key names and amounts never hold control characters.
FALLBACK = '\x1f'

def update_indicator(row):
    if row.get('needsAttention') or '失败' in row.get('status',''):return 'issue'
    if row.get('available'):return 'new'
    if row.get('status','').endswith('已是最新'):return 'ok'
    return 'unknown'

def version_tuple(text):
    match=re.fullmatch(r'v?(\d+)\.(\d+)\.(\d+)',str(text or '').strip())
    return tuple(int(part) for part in match.groups()) if match else None


def update_asset_name(version):
    """The release file this copy updates from; scripts/package.py publishes these names."""
    if MAC_APP:
        return 'starmeter-%s-macos-%s.dmg'%(version,'apple-silicon' if platform.machine()=='arm64' else 'intel')
    if DESKTOP is not None and platform.system()=='Linux':
        return 'starmeter-%s-linux-x64.AppImage'%version
    return 'starmeter-%s%s.zip'%(version,'-windows-x64' if DESKTOP is not None else '')


# Hosts that serve github.com through themselves ({mirror}https://github.com/…), for when GitHub can't be reached:
# the release check and the download go through them in turn (same list as the engine's MIRRORS).
GITHUB_MIRRORS=('https://ghfast.top/','https://ghproxy.net/','https://gh-proxy.com/')


def mirror_list(own=None):
    """The user's own mirrors first (STARMETER_GITHUB_MIRRORS, comma separated, https only), each trusted alone; then
    the built-in ones, trusted only when two agree."""
    found=[]
    for mirror in (own or '').split(','):
        mirror=mirror.strip()
        if not mirror.startswith('https://'):continue
        mirror=mirror if mirror.endswith('/') else mirror+'/'
        if all(known!=mirror for known,_ in found):found.append((mirror,True))
    return found+[(mirror,False) for mirror in GITHUB_MIRRORS if all(known!=mirror for known,_ in found)]


def listed_assets(listing,version):
    """The asset list a release page loads: each file with the SHA-256 GitHub computed, as the API gives it."""
    folder=urllib.parse.urlparse(REPOSITORY).path+'/releases/download/v'+version+'/'
    assets=[]
    for row in listing.split('<li')[1:]:
        link=re.search(r'href="'+re.escape(folder)+r'([\w.+-]+)"',row);digest=re.search(r'sha256:([0-9a-f]{64})\b',row)
        if link and digest:
            assets.append({'name':link[1],'url':REPOSITORY+'/releases/download/v%s/%s'%(version,link[1]),'digest':'sha256:'+digest[1]})
    return assets


def named_version(answer):
    """The version a latest-release answer (status, Location, body) names: where it redirects, with a mirror's prefix
    in front or not, or the first release tag on the page it gives."""
    match=re.search(re.escape(REPOSITORY)+r'/releases/tag/v(\d+\.\d+\.\d+)$',answer[1] or '')
    if match:return match[1]
    match=re.search(re.escape(urllib.parse.urlparse(REPOSITORY).path)+r'/releases/tag/v(\d+\.\d+\.\d+)',answer[2] or '')
    return match[1] if match else None


def mirrored_release(mirrors,current,fetch):
    """The latest release read through mirrors: one of the user's own is taken at its word, the built-in ones only
    when two give the same version and files with the same checksums. No newer version needs no agreeing, but the
    other mirrors are still asked: one whose cache is behind would otherwise hide a release the rest have."""
    current=version_tuple(current);seen=[];no_newer=None
    if not current:return None
    for mirror,own in mirrors:
        answer=fetch(mirror+REPOSITORY+'/releases/latest');version=named_version(answer) if answer else None
        if not version:continue
        page=REPOSITORY+'/releases/tag/v'+version
        if version_tuple(version)<=current:
            no_newer=no_newer or {'latest':version,'page':page,'assets':[]};continue
        answer=fetch(mirror+REPOSITORY+'/releases/expanded_assets/v'+version)
        if not answer or answer[0]!=200:continue
        assets=listed_assets(answer[2],version)
        if not assets:continue
        if own or any(other==version and files==assets for other,files in seen):
            return {'latest':version,'page':page,'assets':assets,'via':mirror}
        seen.append((version,assets))
    return no_newer


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self,*arguments):return None


def mirror_fetch(url):
    """A page through a mirror without following its redirect: (status, Location, body), or None unreached."""
    req=urllib.request.Request(url,headers={'User-Agent':'Starmeter/'+VERSION})
    try:
        with urllib.request.build_opener(_NoRedirect).open(req,timeout=10) as response:
            return response.status,response.headers.get('Location'),response.read(2*1024*1024).decode('utf-8','replace')
    except urllib.error.HTTPError as error:
        location=error.headers.get('Location') if error.headers else None
        if error.fp is not None:error.close()
        return error.code,location,''
    except (OSError,ValueError):return None


def self_update_mirrored(code=0):
    release=mirrored_release(mirror_list(os.environ.get('STARMETER_GITHUB_MIRRORS')),VERSION,mirror_fetch)
    return (release,None) if release else (None,(code,'检查失败',None))


def self_update_web():
    """Discover a release via its public pages when the anonymous API is rate-limited. The asset list
    the release page loads names each file with the SHA-256 GitHub computed, as the API would."""
    try:
        req=urllib.request.Request(REPOSITORY+'/releases/latest',headers={'User-Agent':'Starmeter/'+VERSION})
        with open_public(req, timeout=8) as response:page=response.geturl()
        match=re.fullmatch(re.escape(REPOSITORY)+r'/releases/tag/v(\d+\.\d+\.\d+)',page)
        if not match:return None
        version=match[1]
        if version_tuple(version)<=version_tuple(VERSION):return {'latest':version,'page':page,'assets':[]}
        listing=download(REPOSITORY+'/releases/expanded_assets/v'+version,1024*1024).decode('utf-8','replace')
        assets=listed_assets(listing,version)
        if not any(a['name']==update_asset_name(version) for a in assets):return None
        return {'latest':version,'page':page,'assets':assets}
    except (OSError,ValueError,SelfUpdateError):
        return None


def self_update_load():
    """This plugin's latest GitHub release: a plain GET with no identifiers. No release, a draft
    or a pre-release means there is nothing to offer."""
    req=urllib.request.Request(RELEASES_API,headers={'User-Agent':'Starmeter/'+VERSION,'Accept':'application/vnd.github+json'})
    try:
        with open_public(req, timeout=8) as response:body=response.read(1024*1024+1)
    except urllib.error.HTTPError as error:
        code=error.code
        if code in (403,429):
            release=self_update_web()
            if release:return release,None
        # GitHub failing or out of reach: the mirrors.
        return ({'latest':None},None) if code==404 else self_update_mirrored(code)
    except (OSError,ValueError):return self_update_mirrored()
    try:release=json.loads(body.decode('utf-8')) if len(body)<=1024*1024 else None
    except ValueError:release=None
    if not isinstance(release,dict):return None,(0,'发布信息无法读取',None)
    latest=version_tuple(release.get('tag_name'))
    if not latest or release.get('draft') or release.get('prerelease'):return {'latest':None},None
    page=str(release.get('html_url') or '')
    if not page.startswith(REPOSITORY+'/releases/'):page=REPOSITORY+'/releases'
    assets=[{'name':str(a.get('name') or ''),'url':str(a.get('browser_download_url') or ''),'digest':str(a.get('digest') or ''),'size':a.get('size')}
            for a in release.get('assets') or [] if isinstance(a,dict)]
    return {'latest':'.'.join(map(str,latest)),'page':page,'assets':assets},None


def plugin_update(data):
    release=data.get('self_update') or {};latest=version_tuple(release.get('latest'))
    return release if latest and latest>version_tuple(VERSION) else None


def self_update_state():
    try:
        with open(os.path.join(STATE_DIR,'self-update.json'),encoding='utf-8') as handle:state=json.load(handle)
    except (OSError,ValueError):return {}
    if not isinstance(state,dict) or not isinstance(state.get('at'),(int,float)):return {}
    # A run that never reported back within 15 minutes is treated as over, and so is one whose process (when it says)
    # is gone: it was killed or crashed with the update under way.
    pid=state.get('pid')
    gone=isinstance(pid,int) and not isinstance(pid,bool) and not antigravity.alive(pid)
    if state.get('status')=='running' and (time.time()-state['at']>900 or gone):return {}
    return state


def set_self_update_state(**values):
    write_json_cache(os.path.join(STATE_DIR,'self-update.json'),dict(values,at=time.time()))


def self_update_in_tools(data):
    """Starmeter's own new version as a row of 工具更新, at its top; opened, its own page one level down."""
    page=self_update_lines(data);release=plugin_update(data)
    if not page or not release:return []
    latest=release['latest'];state=self_update_state()
    running=state.get('status')=='running' and state.get('version')==latest
    failed=state.get('status')=='failed' and state.get('version')==latest
    status='正在更新' if running else '更新失败' if failed else '有新版本'
    pill={} if running or failed else {'badge':'更新','panelattention':True}
    row=item(PRODUCT+' · '+status,level=1,paneldetail=VERSION+' → '+latest,panelstatus='issue' if failed else 'new',**pill)
    # Its page but the 当前 → 最新 line, which the row itself says.
    return [row]+['--'+line for line in page[1:] if not line.lstrip('-').startswith('当前 ')]


def self_update_lines(data):
    """A homepage row under 工具更新, present only while a newer Starmeter release exists."""
    release=plugin_update(data);state=self_update_state()
    if not release:return []
    if MAC_APP or DESKTOP is not None:
        asset=update_asset_name(release['latest'])
        if not any(a.get('name')==asset for a in release.get('assets',[])):return []
        return [item(PRODUCT,badge='可更新 '+release['latest'],panelattention=True,**logo_mark(MENU_ICON_SIZE)),
                item('打开 GitHub 发布页',level=1,href=REPOSITORY+'/releases/tag/v'+release['latest'],sfimage='arrow.up.right')]
    latest=release['latest'];running=state.get('status')=='running' and state.get('version')==latest
    failed=state.get('status')=='failed' and state.get('version')==latest
    badge='正在更新' if running else '更新失败' if failed else '可更新 '+latest
    rows=[item(PRODUCT,badge=badge,panelattention=not failed,**logo_mark(MENU_ICON_SIZE)),
          item('当前 '+VERSION+' → 最新 '+latest,level=1,color=MUTED,size=11)]
    if running:rows.append(item('正在下载并安装，完成后自动刷新',level=1,color=MUTED,size=11))
    else:
        if failed:rows.append(item(str(state.get('reason') or '更新失败'),level=1,paneldetail='日志：'+os.path.join(STATE_DIR,'logs','self-update.log'),panelstatus='issue'))
        rows.append(item(('重试更新到 ' if failed else '更新到 ')+latest+'…',level=1,sfimage='arrow.down.circle',**act('update-self')))
    rows.append(item('查看更新内容',level=1,href=release['page'],sfimage='arrow.up.right'))
    return rows


class SelfUpdateError(Exception):
    pass


def download(url,limit):
    req=urllib.request.Request(url,headers={'User-Agent':'Starmeter/'+VERSION})
    with open_public(req, timeout=30) as response:body=response.read(limit+1)
    if len(body)>limit:raise SelfUpdateError('安装包大小异常')
    return body


def reachable(url):
    """A byte of the file within ten seconds: a source that can't be reached is passed over in seconds."""
    req=urllib.request.Request(url,headers={'User-Agent':'Starmeter/'+VERSION,'Range':'bytes=0-0'})
    try:
        with open_public(req, timeout=10) as response:response.read(64*1024);return True
    except (OSError,ValueError):return False


def checked_from(sources,digest,get=None,probe=None):
    """The first source that gives a file with the SHA-256 digest; each but the last is probed first, and a file that
    doesn't match is a bad copy, so the next source is tried."""
    get=get or download;probe=probe or reachable;failure=None
    for index,source in enumerate(sources):
        if index+1<len(sources) and not probe(source):continue
        try:data=get(source,50*1024*1024)
        except SelfUpdateError as error:failure=str(error);continue
        except (OSError,ValueError):continue
        if hashlib.sha256(data).hexdigest()==digest:return data
        failure='安装包校验失败'
    raise SelfUpdateError(failure or '下载失败：GitHub 和镜像都连不上')


def release_sources(release,expected):
    """GitHub first, then the mirrors; the mirror the release was read through first when GitHub couldn't be reached."""
    mirrors=[mirror for mirror,_ in mirror_list(os.environ.get('STARMETER_GITHUB_MIRRORS'))];via=release.get('via')
    if via:return [via+expected]+[mirror+expected for mirror in mirrors if mirror!=via]+[expected]
    return [expected]+[mirror+expected for mirror in mirrors]


def install_release(version,log):
    """Download one release from this repository only, check its published SHA-256, unpack it
    privately and run the installer it ships with. Backups and user settings are the installer's job."""
    release=plugin_update({'self_update':read_cache('self_update').get('payload') or {}})
    if not release or release['latest']!=version:
        fresh,_=self_update_load();release=plugin_update({'self_update':fresh or {}})
    if not release or release['latest']!=version:raise SelfUpdateError('找不到版本 '+version+' 的发布')
    name='starmeter-%s.zip'%version;expected=REPOSITORY+'/releases/download/v%s/%s'%(version,name)
    assets={a['name']:a for a in release['assets']}
    if assets.get(name,{}).get('url')!=expected:raise SelfUpdateError('发布中没有安装包')
    # GitHub computes each asset's SHA-256 itself; releases publish no separate checksum files.
    digest=assets[name].get('digest') or ''
    if not digest.startswith('sha256:'):raise SelfUpdateError('发布中没有校验值')
    digest=digest[7:]
    if not re.fullmatch(r'[0-9a-f]{64}',digest):raise SelfUpdateError('校验值格式错误')
    archive=checked_from(release_sources(release,expected),digest)
    folder=tempfile.mkdtemp(prefix='starmeter-update-')
    try:
        path=os.path.join(folder,name)
        with open(path,'wb') as handle:handle.write(archive)
        root='starmeter-%s/'%version
        with zipfile.ZipFile(path) as bundle:
            if any(not n.startswith(root) or '..' in n.split('/') for n in bundle.namelist()):
                raise SelfUpdateError('安装包结构异常')
        # ditto keeps the panel's executable bits, which zipfile would drop.
        subprocess.run(['/usr/bin/ditto','-x','-k',path,folder],check=True,capture_output=True,timeout=120)
        result=subprocess.run([sys.executable,os.path.join(folder,root,'install.py'),'--plugin-dir',PLUGIN_DIR,'--no-refresh'],
                              stdin=subprocess.DEVNULL,capture_output=True,text=True,timeout=600)
        os.makedirs(os.path.dirname(log),mode=0o700,exist_ok=True)
        with open(os.open(log,os.O_WRONLY|os.O_CREAT|os.O_TRUNC,0o600),'w') as handle:
            handle.write('Starmeter %s → %s\nexit %d\n\n%s\n%s'%(VERSION,version,result.returncode,result.stdout,result.stderr))
        if result.returncode:raise SelfUpdateError('安装程序退出码 %d'%result.returncode)
    except (OSError,zipfile.BadZipFile,subprocess.SubprocessError) as error:
        raise SelfUpdateError('安装失败：'+type(error).__name__) from None
    finally:
        shutil.rmtree(folder,ignore_errors=True)


def self_update_worker(version):
    """Detached from the menu run: one update at a time, then reload the panel and SwiftBar."""
    os.makedirs(STATE_DIR,mode=0o700,exist_ok=True)
    with open(os.path.join(STATE_DIR,'self-update.lock'),'a') as lock:
        try:fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        except BlockingIOError:
            # Another update holds the lock: the 正在更新 a click left for this version is taken back, not left for a
            # quarter of an hour; a mark a run wrote itself (with its process) stays.
            state=self_update_state()
            if state.get('status')=='running' and state.get('version')==version and 'pid' not in state:
                set_self_update_state(status='waiting',version=version)
            return 0
        set_self_update_state(status='running',version=version,pid=os.getpid())
        try:
            install_release(version,os.path.join(STATE_DIR,'logs','self-update.log'))
        except (SelfUpdateError,OSError,ValueError) as error:
            set_self_update_state(status='failed',version=version,reason=str(error) or '更新失败')
            notify('插件更新失败：'+(str(error) or '未知原因'),'详情见 SwiftBarToken/logs/self-update.log')
        else:
            set_self_update_state(status='done',version=version);invalidate_caches(['self_update'])
            # The running panel is the old build; it reopens from the new one on the next click.
            subprocess.run(['osascript','-e','if application id "cc.opencodex.swiftbar.panel" is running then tell application id "cc.opencodex.swiftbar.panel" to quit'],
                           capture_output=True,timeout=8,check=False)
            notify('插件已更新到 '+version,subtitle='Starmeter 插件更新')
        refresh_swiftbar()
    return 0


def app_update_lines(data):
    # By their light: a newer version first, then up to date, then a failed check, the unchecked last.
    rank={'new':0,'ok':1,'issue':2}
    rows=sorted(update_rows(data),key=lambda row:rank.get(update_indicator(row),3))
    # Starmeter's own new version, first among the tools.
    own=self_update_in_tools(data)
    count=update_attention_count(rows)+(1 if own and 'panelattention=true' in own[0] else 0)
    running=any(r['id']=='opencodex' for r in rows) and auto_update_state().get('status')=='running'
    status=('%d 项待更新'%count) if count else ('自动更新中' if running else None)
    lines=[item('工具更新',badge=status,panelattention=bool(count),sfimage='arrow.down.circle')]+own
    if not rows:lines.append(item('尚未勾选工具',level=1,color=MUTED,size=11))
    for row in rows:
        label=row['name']+' · '+row['status'].replace('自动更新已开启 · ','')
        if row.get('manual'):
            note=row.get('note') or '没有公开的版本接口'
            detail=str(row['current'])+' · '+note if row.get('current') else note
        elif row.get('status')=='未安装':detail='点击打开官网'
        else:detail=row.get('current') or '版本待确认'
        if row.get('available'):detail+=' → '+str(row.get('latest'))
        if row.get('channel'):detail+=' · '+row['channel']
        if row.get('reason'):detail+='\n'+row['reason']
        # Claude's new version is handed out in turns, by each computer's own ID: this Claude may say it is up to date.
        if row.get('available') and row.get('id')=='claude':detail+='\n新版本由 Anthropic 分批推送，Claude 里可能过几天才提示更新'
        # A row with an update says so at its right, a pill to click (更新).
        pill={'badge':'更新','panelattention':True} if row.get('available') else {}
        if row.get('available') and row.get('command'):
            # The CLI's update by its channel: brew upgrade, npm install -g or its own update.
            detail+='\n点击运行 '+row['command']
            lines.append(item(label,level=1,paneldetail=detail,panelstatus=update_indicator(row),**pill,**act('update-cli',row['id'])))
        else:
            if row.get('available') and row.get('app'):detail+='\n点击打开 App 更新'
            elif row.get('available'):detail+='\n点击打开下载页'
            lines.append(item(label,level=1,href=row['href'],paneldetail=detail,panelstatus=update_indicator(row),**pill))
    lines.append('-----')
    if any(not r.get('manual') for r in rows):lines.append(item('立即检查更新',level=1,sfimage='arrow.clockwise',**act('check-app-updates')))
    if terminal_jobs.latest_log(STATE_DIR,[r['id'] for r in rows]):
        lines.append(item('查看最近 CLI 更新日志',level=1,sfimage='doc.text',**act('open-cli-update-log')))
    lines.append(item('选择工具…',level=1,sfimage='square.grid.2x2',**act('panel-modules')))
    return lines


def resource_lines(data):
    lines=[]
    for service in catalog.SERVICES:
        key=service.key
        if not module_enabled(key):continue
        if key=='chatgpt':lines.extend(chatgpt_lines(data))
        elif key=='claude-subscription':lines.extend(claude_subscription_lines(data))
        elif key=='qoder-subscription':lines.extend(qoder_subscription_lines(data))
        elif key=='cursor-subscription':lines.extend(cursor_subscription_lines(data))
        elif key=='gemini-subscription':lines.extend(gemini_subscription_lines(data))
        elif service.category=='API':lines.extend(api_lines(key,data))
        elif key in ACCOUNT_SOURCES:lines.extend(provider_account_lines(key,data))
        else:lines.extend(portal_service_lines(key))
        lines.extend(payback_lines(key))
        lines.extend(status_lines(key,data))
    return lines+(['---'] if lines else [])


def times_over(ratio):
    return ('%.1f'%ratio if ratio<100 else '%d'%round(ratio))+' 倍'


def payback_lines(key):
    """A subscription weighed against this month's API-equivalent cost of its Harness: how many times over the
    month has paid for it. The price is what the user wrote down; the cost is the card's own estimate."""
    source=catalog.SUBSCRIPTION_USAGE.get(key)
    if not source:return []
    price=view_settings()['subscriptionPrices'].get(key)
    rows=[item('订阅月费…',level=1,sfimage='dollarsign.circle',badge=money_text(price,'USD')+'/月' if price else '未填写',**act('set-subscription-price',key))]
    if not price:return rows
    name=dict((k,label) for k,label,_ in preferences.MODULES)[source]
    # The month's own figures when the tool is on the homepage; otherwise its month read on its own.
    record=read_cache(range_cache_name('month')) if module_enabled(source) else read_cache(PAYBACK_MONTH+source)
    usage=(record.get('payload') or {}).get(source)
    if not isinstance(usage,dict) or not usage.get('summary'):
        # No records of the tool this month says why (none found, a folder to choose); else it's on its way.
        why=usage.get('error') if isinstance(usage,dict) else None
        rows.append(item('本月回本',level=1,badge=str(why) if why else '待同步',color=MUTED,size=11))
    else:
        summary=usage['summary'];cost=max(0.0,float(summary.get('estimatedCostUsd') or 0));unpriced=int(summary.get('unpricedRequests') or 0)
        detail='本月 %s 的 API 等值 %s，订阅 %s/月'%(name,money_text(cost,'USD'),money_text(price,'USD'))+('；其中 %d 次未定价，未计入'%unpriced if unpriced else '')
        rows.append(item('本月回本',level=1,sfimage='chart.line.uptrend.xyaxis',badge=times_over(cost/price),paneldetail=detail))
    return rows


def set_subscription_price(key):
    """Ask what a subscription costs a month; an empty answer clears it."""
    if key not in catalog.SUBSCRIPTION_USAGE:raise ValueError('invalid subscription')
    price=view_settings()['subscriptionPrices'].get(key)
    answer=text_dialog('%s 每月多少美元？用来算本月用量是订阅价的几倍。留空清除。'%catalog.BY_KEY[key].label,'%g'%price if price else '',title='订阅月费')
    if answer is None:return
    try:preferences.update(STATE_DIR,'subscription-price',key,answer.strip().lstrip('$').replace(',','').removesuffix('/月').strip())
    except ValueError:dialog_error('金额无效','请填写大于 0 的数字（美元），或留空清除。')
    schedule_background_refresh()


def claude_usage_stale(payload):
    now=time.time()
    if payload.get('stale',True) or now-payload.get('updatedAt',0)>600:return True
    for row in payload.get('windows',[]):
        if not row.get('resetsAt'):continue
        try:
            if parse_iso(row['resetsAt']).timestamp()<=now:return True
        except (ValueError,TypeError,OverflowError):return True
    return False


def claude_retry_pending():
    if not view_settings()['claudeOAuthUsage']:return 0
    requested=read_cache('claude-retry').get('requestedAt',0)
    handled=(read_cache('claude_subscription').get('payload') or {}).get('handledRetryAt',0)
    return requested if requested>handled else 0


def claude_subscription_cached():
    # An older request can finish after the user clicks retry. Keep the request
    # pending until a result acknowledges its timestamp, even if the cache is now fresh.
    if claude_retry_pending():invalidate_caches(['claude_subscription'])
    return cached_fetch('claude_subscription',claude_subscription_load,60)


def claude_subscription_load():
    # Code OAuth is independent of browser cookies and does not invoke a model.
    if view_settings()['claudeOAuthUsage']:
        requested=read_cache('resource-checks').get('claude-subscription',0)
        # 立即刷新用量 is an explicit retry: renew once even after a failed renewal for this login.
        retry=claude_retry_pending()
        payload,error=claude_oauth.fetch(STATE_DIR,consent=True,requested_at=max(requested,retry),force=bool(retry))
        handled=retry or (read_cache('claude_subscription').get('payload') or {}).get('handledRetryAt',0)
        if handled:payload=dict(payload,handledRetryAt=handled)
        if error:payload=dict(payload,fetchError=error[1])
        # Publish errors as their own state; don't reuse a different App account.
        return payload,None
    app=dict(claude_desktop.subscription(source_path('claude')),source='app-snapshot')
    app['stale']=claude_usage_stale(app)
    code=claude_local.snapshot(STATE_DIR) if claude_local.enabled(STATE_DIR) else None
    candidates=[v for v in (app,code) if v and v.get('windows')]
    manual=read_cache('claude_subscription_manual')
    if view_settings()['claudeLiveUsage'] and manual.get('root')==source_path('claude'):
        payload=manual.get('payload')
        if payload and payload.get('windows'):
            candidates.append(dict(payload,stale=claude_usage_stale(payload)))
    fresh=[v for v in candidates if not v.get('stale')]
    if fresh:return max(fresh,key=lambda v:v.get('updatedAt',0)),None
    if candidates:return max(candidates,key=lambda v:v.get('updatedAt',0)),None
    return code or app,None


def known_share(window):
    """A window whose share left is a number: one missing or null is no reading, not a full window (shown as 已用 100%
    in red it said the plan was spent)."""
    return isinstance(window,dict) and isinstance(window.get('remaining'),(int,float)) and not isinstance(window['remaining'],bool)


def reserve_level(stale=False):
    """订阅额度框架 (AGENTS.md): once the windows are used up, what is left to spend (Credits, extra usage, on-demand)
    is the homepage's value, in orange: still usable, on the reserve. Red is for used up with nothing left."""
    return None if stale else 'warning'


def reserve_week(on_reserve,limits):
    """On the reserve the value is what is left to spend; the window's share used goes under it: the bars' names say
    it when there are two, a name under the single bar (本周已用 100%, worded as the headline's) when there is one."""
    return '%s已用 %g%%'%(limits[0][0],round(min(100,max(0,float(limits[0][1]))),1)) if on_reserve and len(limits)==1 else None


def reserve_share_level(on_reserve,used,stale=False):
    """On the reserve the bar and its share are coloured by the window itself (used up is red), as paired bars are;
    the value, what is left to spend, keeps the reserve's orange."""
    return usage_level(used,stale) if on_reserve and used is not None else None


def reserve_share(on_reserve,used):
    """On the reserve the value is what is left to spend, not 已用 X%, so the share used goes beside it for the row's
    bar (with one window there is no pair of bars to show it)."""
    return '%g'%round(min(100,max(0,float(used))),1) if on_reserve and used is not None else None


def usage_level(percent,stale=False):
    if stale:return None
    return 'critical' if percent>=90 else 'warning' if percent>=70 else 'normal'


def pace_text(used,resets_at,span,now=None):
    """Pace through a window: the share used less the share of the window gone by. Positive runs out before the
    reset at this rate. None when the window's length or reset isn't known, or now is outside it."""
    if not span or not resets_at:return None
    now=time.time() if now is None else now;start=resets_at-span
    if not start<=now<resets_at:return None
    ahead=float(used)-100*(now-start)/span
    if abs(ahead)<3:return '与匀速持平'
    return '比匀速%s %d%%'%('多用' if ahead>0 else '少用',round(abs(ahead)))


def window_detail(used,resets_at,span,read_at,failed=False):
    """A window row's second line: when it resets, and its pace as of the reading while that is current
    (under 10 minutes old and not followed by a failed refresh)."""
    if not resets_at:return None
    reset=datetime.fromtimestamp(resets_at,local_zone())
    # The service often returns xx:59:59.999 for an xx:00 reset.
    parts=['重置于 '+(reset+timedelta(seconds=30)).strftime('%m/%d %H:%M')]
    if read_at and not failed and time.time()-read_at<=600:parts.append(pace_text(used,resets_at,span,read_at))
    return ' · '.join(p for p in parts if p)


def claude_span(w):
    # Statusline and older cached readings carry no length; their labels still say it.
    return w.get('span') or (5*3600 if w['label']=='5 小时' else 7*86400 if w['label'].endswith('本周') else None)


def minimax_span(w):
    if w.get('startsAt') and w.get('resetsAt'):return w['resetsAt']-w['startsAt']
    return 7*86400 if w['name'].endswith('本周额度') else None


def used_text(percent):
    """Every subscription reports the share already used, worded like the API rows' 本月已用."""
    return '已用 %g%%'%round(min(100,max(0,float(percent))),1)


def headline_used(week,tightest):
    """A plan's homepage figure: its week's share as 本周已用 X% when it has a weekly window, else the tightest as
    已用 X%; (share, text), or None."""
    if week is not None:return week,'本周'+used_text(week)
    if tightest is not None:return tightest,used_text(tightest)
    return None


# Between a homepage bar's name, share, level, place, group and marks in panelgauges; the bars themselves are split by
# FALLBACK.
GAUGE_FIELD='\x1e'


def headline_pair(limits):
    """The two limits a plan's homepage row draws as bars on one line, each (place, group, name, share used), from
    (name, used, five hours?): the five-hour one, or else the first, and the tightest of the rest (the week, or a
    model's own limit when that is tighter), so the row's figure (the tightest of all) is always one of the two. Places
    0 and 1 are the first line's left (five hours) and right (the week), 2 and 3 the second's; the group is the model
    group a line is for (Gemini 订阅's), on its first bar. Fewer than two limits keep the single bar."""
    if len(limits)<2:return []
    first=next((i for i,limit in enumerate(limits) if limit[2]),0)
    tightest=max((limit for i,limit in enumerate(limits) if i!=first),key=lambda limit:limit[1])
    return [(0,'',limits[first][0],limits[first][1]),(1,'',tightest[0],tightest[1])]


def plan_bars(limits):
    """A plan's homepage bars, as headline_pair gives them. Two limits draw headline_pair. Three or more draw every
    limit, up to four: the plan's own five hours (left) and week (right) on the first line, the rest (a model's own
    limits, Fable's or Spark's) on a second line in the order read, so a Max plan's 5 小时, 本周 and Fable all show.
    Past four, the second line keeps the tightest two of the rest, so the tightest of all is always drawn."""
    if len(limits)<3:return headline_pair(limits)
    five=next((i for i,limit in enumerate(limits) if limit[2]),None)
    week=next((i for i,limit in enumerate(limits) if i!=five and limit[0]=='本周'),None)
    free=iter(i for i in range(len(limits)) if i not in (five,week))
    left=five if five is not None else next(free)
    right=week if week is not None else next(free)
    rest=[i for i in range(len(limits)) if i not in (left,right)]
    if len(rest)>2:
        keep=sorted(rest,key=lambda i:-limits[i][1])[:2]
        rest=[i for i in rest if i in keep]
    bars=[(0,'',limits[left][0],limits[left][1]),(1,'',limits[right][0],limits[right][1])]
    return bars+[(2+offset,'',limits[i][0],limits[i][1]) for offset,i in enumerate(rest)]


def gauges(bars,stale):
    """The panel's bars under a homepage row, each its name, share, level, place, group and marks (image:1 for a
    template, :0 otherwise, split by commas: the group's logos, drawn at the right end of its line's names); none
    while the figures are stale or the last read failed, as a single bar isn't drawn then either."""
    if len(bars)<2 or stale:return None
    def field(bar):
        place,group,name,used=bar[:4];marks=bar[4] if len(bar)>4 else []
        return GAUGE_FIELD.join([name,'%g'%round(min(100,max(0,float(used))),1),usage_level(used),str(place),group,
                                 ','.join('%s:%d'%(image,template) for image,template in marks)])
    return FALLBACK.join(field(bar) for bar in bars)


def gemini_bars_marked(windows):
    """Gemini 订阅's bars, each group's line marked with its logos: Gemini's, and Claude's with OpenAI's."""
    def mark(key):
        icon=brand_icon(key)
        return (icon['image'],False) if icon.get('image') else (icon['templateimage'],True) if icon.get('templateimage') else None
    keys={'Gemini':('gemini-subscription',),'Claude 和 GPT':('claude-api','chatgpt-api')}
    return [bar+([m for m in map(mark,keys.get(bar[1],())) if m],) for bar in gemini_bars(windows)]


def claude_subscription_lines(data):
    payload=data.get('claude_subscription')
    if not payload:
        # Rendering reads caches only. The Code login read, and a renewal that can wait ~30s for Claude Code,
        # run in the background; only the local snapshots are read here.
        payload={'source':'claude-oauth','state':'待同步'} if view_settings()['claudeOAuthUsage'] else claude_subscription_load()[0]
    windows=payload.get('windows') or []
    live=payload.get('source') in ('live','claude-oauth');error=data.get('claude_subscription_error')
    if payload.get('fetchError'):error=(0,payload['fetchError'],None)
    stale=claude_usage_stale(payload)
    # The tightest, like every other plan; the homepage's two bars name the limits.
    # 本周已用: the week's own window (本周); with none, the tightest.
    week=next((w['used'] for w in windows if w.get('label')=='本周'),None)
    headline=headline_used(week,max((w['used'] for w in windows),default=None))
    value=headline[1] if headline and not stale else payload.get('state','暂无本机用量快照')
    if windows and stale:value='用量待更新' if live else '本机用量待更新'
    failed=refresh_failed(error)
    # 订阅额度框架: a window used up with extra usage on, what is left of it is the value, in orange.
    extra_on=payload.get('extraUsage') if isinstance(payload.get('extraUsage'),dict) and payload['extraUsage'].get('enabled') else None
    # Only with something left to spend: no limit, or at least one displayed cent left; spent, red 已用 100% (R9-3, R10-13).
    left=extra_on is not None and (not extra_on.get('limit') or float(extra_on['limit'])-float(extra_on.get('used') or 0)>=0.005)
    on_reserve=bool(windows) and not stale and max(w['used'] for w in windows)>=100 and left
    if on_reserve:
        symbol='$' if extra_on.get('currency','USD')=='USD' else extra_on['currency']+' '
        value='额外用量剩 %s%.2f'%(symbol,max(0,extra_on['limit']-extra_on['used'])) if extra_on.get('limit') else '在用额外用量'
    # Like every other module: the last good figures stay, marked as a failed refresh.
    value=with_failure(value,bool(windows) and not stale,failed)
    source={'claude-oauth':'Code 登录','live':'App 登录 · 手动查询','claude-code':'Code 本机回传','app-snapshot':'App 本机快照'}.get(payload.get('source'),'Claude App 本机快照')
    limits=[(w['label'],w['used'],claude_span(w)==5*3600) for w in windows]
    rows=[item('Claude 订阅',badge=value,panelgauges=gauges(plan_bars(limits),stale or failed),paneldetail=reserve_week(on_reserve,limits),**brand_icon('claude-subscription'),panelusagelevel=reserve_level(failed) if on_reserve else usage_level(headline[0] if headline else 0,stale or failed or not windows),
               panelshare=reserve_share(on_reserve,max((w['used'] for w in windows),default=None)),
               panelsharelevel=reserve_share_level(on_reserve,max((w['used'] for w in windows),default=None),stale or failed)),
          item('来源 · '+source,level=1,color=MUTED,size=10)]
    for w in windows:
        try:resets=parse_iso(w['resetsAt']).timestamp() if w.get('resetsAt') else None
        except (ValueError,TypeError,OverflowError):resets=None
        rows.append(item(w['label'],badge=used_text(w['used']),paneldetail=window_detail(w['used'],resets,claude_span(w),payload.get('updatedAt'),stale or failed),
                         level=1,panelusagelevel=usage_level(w['used'],stale or failed)))
    extra=payload.get('extraUsage')
    if isinstance(extra,dict) and extra.get('enabled'):
        symbol='$' if extra.get('currency','USD')=='USD' else extra['currency']+' '
        money=lambda value:symbol+'%.2f'%value
        rows.append(item('额外用量 · 本月',badge=money(extra['used'])+(' / '+money(extra['limit']) if extra.get('limit') else ''),level=1,
                         paneldetail='剩余 '+money(max(0,extra['limit']-extra['used'])) if extra.get('limit') else '未设置每月上限'))
        if isinstance(extra.get('balance'),(int,float)):rows.append(item('额外用量余额',badge=money(extra['balance']),level=1))
    elif isinstance(extra,dict):rows.append(item('额外用量',badge='未开启',level=1,color=MUTED,size=10))
    # Failures and stale data are explained once here, like every other source, not on each row.
    age=freshness({'_fetchedAt':payload['updatedAt']}) if windows else ''
    # 立即刷新: with the sign-in read, the Claude retry (its own backoff, CLAUDE-QUOTA-2); otherwise a read again now.
    oauth=view_settings()['claudeOAuthUsage'];again=act('retry-claude-usage') if oauth else act('refresh-now','claude-subscription')
    if failed:rows.append(refresh_now_row(again,'刷新失败',str(error[1])+('\n保留最近一次成功的数据 · '+age if windows else ''),True))
    elif windows:rows.append(refresh_now_row(again,age,'数据待更新' if stale else None,False))
    elif oauth:rows.append(item('立即刷新',level=1,sfimage='arrow.clockwise',**again))
    if oauth:
        if failed:rows.append(item('重新授权读取登录…',level=1,sfimage='lock',**act('reauthorize-claude-oauth')))
    else:
        rows.append(item('启用 Claude Code 登录查询…',level=1,sfimage='arrow.triangle.2.circlepath',paneldetail='主动获取订阅用量，不读取 Cookie',**act('set-claude-oauth','true')))
    app=installed_app_path('Claude')
    rows.extend([item('打开 Claude',level=1,sfimage='macwindow',href='file://'+urllib.parse.quote(app) if app else 'https://claude.ai/'),
                 item('打开订阅用量',level=1,sfimage='arrow.up.right',href=catalog.BY_KEY['claude-subscription'].url)])
    return rows


def snapshot_time(stamp):
    at=datetime.fromtimestamp(stamp,local_zone())
    return at.strftime('%H:%M' if at.date()==datetime.now(local_zone()).date() else '%m/%d %H:%M')


def credits_amount(value):
    return '%g'%round(value,1) if value<1000 else '{:,.0f}'.format(value)


def qoder_subscription_lines(data):
    """Plan and add-on Credits from the Qoder CN app's last logged summary, with when it was logged."""
    service=catalog.BY_KEY['qoder-subscription'];payload=data.get('qoder_subscription') or {}
    error=data.get('qoder_subscription_error');failed=refresh_failed(error)
    windows=[(name,q) for name,q in (('套餐 Credits',payload.get('plan')),('加购 Credits',payload.get('addOn'))) if isinstance(q,dict) and q.get('total')]
    observed=payload.get('observedAt')
    # The app only logs a summary when its Credits panel is opened; an older one is labelled, not passed off as current.
    stale=not observed or time.time()-observed>600
    most=max((100*q['used']/q['total'] for _,q in windows),default=None)
    if windows:badge=used_text(most)+(' · 截至 '+snapshot_time(observed) if stale else '')
    elif observed:badge='额度已用完' if payload.get('exceeded') else '无 Credits 额度'
    else:badge='暂无本机记录' if connection_ready('qoder-subscription') else '未发现 Qoder'
    rows=[item(service.label,badge=with_failure(badge,bool(windows),failed),**brand_icon('qoder-subscription'),
               panelusagelevel=usage_level(most,stale or failed) if windows else None),
          item('来源 · Qoder 本机记录',level=1,color=MUTED,size=10)]
    for name,q in windows:
        used=100*q['used']/q['total'];detail='%s / %s · 剩余 %s'%(credits_amount(q['used']),credits_amount(q['total']),credits_amount(q['remaining']))
        if name=='套餐 Credits' and payload.get('resetsAt'):detail+='\n重置于 '+datetime.fromtimestamp(payload['resetsAt'],local_zone()).strftime('%m/%d %H:%M')
        rows.append(item(name,badge=used_text(used),paneldetail=detail,level=1,panelusagelevel=usage_level(used,stale or failed)))
    hint='在 Qoder 窗口右下角打开 Credits 用量后更新'
    if failed:rows.append(refresh_now_row(act('refresh-now','qoder-subscription'),'刷新失败',str(error[1]),True))
    elif observed:rows.append(refresh_now_row(act('refresh-now','qoder-subscription'),freshness({'_fetchedAt':observed}),hint if stale else None,False))
    else:rows.append(item(hint,level=1,color=MUTED,size=10))
    app=update_app_path('qoder')
    if app:rows.append(item('打开 Qoder',level=1,sfimage='macwindow',href='file://'+urllib.parse.quote(app)))
    rows.append(item('打开订阅用量',level=1,sfimage='arrow.up.right',href=service.url))
    return rows


def cursor_subscription_lines(data):
    """This billing cycle's included usage from the Cursor account, once the user lets the plugin read it."""
    service=catalog.BY_KEY['cursor-subscription'];enabled=view_settings()['cursorUsage']
    payload=(data.get('cursor_subscription') or {}) if enabled else {};error=data.get('cursor_subscription_error') if enabled else None
    failed=refresh_failed(error);percent=payload.get('percent');end=payload.get('cycleEnd');start=payload.get('cycleStart')
    # 订阅额度框架: the cycle's included usage used up with on-demand on, what is left of it is the value, in orange.
    on_demand=payload.get('onDemand') if isinstance(payload.get('onDemand'),dict) and payload['onDemand'].get('enabled') else None
    # Not with an unlimited plan: nothing to run out of, so no reserve and no full bar.
    # Only with something left to spend: no limit, or at least one displayed cent left; spent, red 已用 100% (R9-3, R10-13).
    left=on_demand is not None and (not on_demand.get('limitCents') or float(on_demand['limitCents'])-float(on_demand.get('usedCents') or 0)>=0.5)
    on_reserve=percent is not None and percent>=100 and left and not payload.get('unlimited')
    if not enabled:badge='未开启读取'
    elif payload.get('unlimited'):badge='不限量'
    elif on_reserve:badge='按需剩 $%.2f'%max(0,(on_demand['limitCents']-on_demand.get('usedCents',0))/100) if on_demand.get('limitCents') else '在用按需用量'
    elif percent is not None:badge=used_text(percent)
    else:badge='暂无套餐用量' if payload else '待同步'
    rows=[item(service.label,badge=with_failure(badge,percent is not None,failed),paneldetail=reserve_week(on_reserve,[('本周期',percent or 0,False)]),**brand_icon('cursor-subscription'),
               panelusagelevel=(reserve_level(failed) if on_reserve else usage_level(percent,failed)) if percent is not None else None,
               panelshare=reserve_share(on_reserve,percent),panelsharelevel=reserve_share_level(on_reserve,percent,failed)),
          item('来源 · Grok Build 账户（cursor.com）',level=1,color=MUTED,size=10)]
    if percent is not None:
        # Like every window: the share, then 重置于 … · pace on its second line; the dollars get their own row.
        rows.append(item('本周期',badge=used_text(percent),paneldetail=window_detail(percent,end,end-start if end and start else None,payload.get('_fetchedAt'),failed),
                         level=1,panelusagelevel=usage_level(percent,failed)))
        if payload.get('limitCents'):rows.append(item('套餐额度',badge='$%.2f / $%.2f'%(payload['usedCents']/100,payload['limitCents']/100),level=1))
    extra=payload.get('onDemand') or {}
    if payload:rows.append(item('按需用量',badge=('$%.2f'%(extra.get('usedCents',0)/100)+(' / $%.2f'%(extra['limitCents']/100) if extra.get('limitCents') else '')) if extra.get('enabled') else '未开启',level=1))
    if enabled:
        rows.append(refresh_row('cursor-subscription',payload,error))
        # An encrypted desktop login: read from the keychain once the user allows it here, macOS asking them.
        keychain=view_settings()['cursorKeychain']
        if sys.platform=='darwin' and (keychain or cursor.login_encrypted(HOME)):
            detail=('用钥匙串里的“Cursor Safe Storage”解开 Grok Build 的登录，令牌只在内存中使用' if keychain
                    else '这个版本的 Grok Build 把登录加密存进了钥匙串；打开后 macOS 会询问是否允许，选“始终允许”')
            rows.append(item('从钥匙串读取登录',level=1,sfimage='lock',checked=keychain,paneldetail=detail,**act('set-cursor-keychain','false' if keychain else 'true')))
    else:rows.append(item('读取 Grok Build 用量记录…',level=1,sfimage='arrow.triangle.2.circlepath',paneldetail='用本机 Grok Build 登录查询 cursor.com，令牌只在内存中使用',**act('set-cursor-usage','true')))
    app=update_app_path('cursor')
    if app:rows.append(item('打开 Grok Build',level=1,sfimage='macwindow',href='file://'+urllib.parse.quote(app)))
    rows.append(item('打开用量与账单',level=1,sfimage='arrow.up.right',href=service.url))
    return rows


def antigravity_app():
    """Antigravity's app, where it is installed."""
    return installed_app_path('Antigravity')


def gemini_windows(payload,now):
    """Gemini 订阅's windows as last read: Gemini's first, then Claude's with GPT's, each five hours before the week; a
    window past its reset has filled again (none used, no reset known) and keeps its place, so the bars stay whole."""
    past=lambda w:isinstance(w.get('resetsAt'),(int,float)) and not isinstance(w.get('resetsAt'),bool) and w['resetsAt']<=now
    windows=[dict(w,remaining=100.0,resetsAt=None) if past(w) else w for w in payload.get('windows') or [] if known_share(w)]
    return sorted(windows,key=lambda w:({'gemini':0,'3p':1}.get(w.get('group'),2),w.get('window')!='5h'))


def gemini_window_name(window):
    """A window's name: 5 小时 and 本周 for Gemini's own, the group's name after them for the others, so that a narrow
    column (the command line's) that cuts the name still tells the two apart."""
    span='5 小时' if window.get('window')=='5h' else '本周'
    if window.get('group')=='gemini':return span
    if window.get('group')=='3p':return span+' · Claude 和 GPT'
    return '%s · %s'%(span,window.get('groupName') or '')


def gemini_bars(windows):
    """Gemini 订阅's homepage bars. Its two groups are separate allowances (Gemini's models, and Claude's with GPT's,
    picked between by the model one uses), so each has a line of its own, every window in it: its five hours on the
    left, its week on the right, as on every plan's row (a window it lacks leaves its place empty), the group named on
    the line's first bar; the panel heads the second line with it. A single group draws its two windows on one line."""
    used=lambda w:100-w.get('remaining',0);five=lambda w:w.get('window')=='5h';span=lambda w:'5 小时' if five(w) else '本周'
    groups={}
    for w in windows:
        name={'gemini':'Gemini','3p':'Claude 和 GPT'}.get(w.get('group')) or (w.get('groupName') if isinstance(w.get('groupName'),str) else '')
        groups.setdefault(name,[]).append(w)
    if len(groups)<2:return headline_pair([(gemini_window_name(w),used(w),five(w)) for w in windows])
    groups=list(groups.items())[:2]
    bars=[]
    for line,(name,group) in enumerate(groups):
        for column in (0,1):
            matching=[w for w in group if five(w)==(column==0)]
            if not matching:continue
            # The tightest of them, the earlier on a tie (Antigravity gives one of each length).
            window=max(matching,key=used);first=not any(bar[0]//2==line for bar in bars)
            bars.append((line*2+column,name if first else '',span(window),used(window)))
    return bars


def gemini_span(window):
    """How long a window runs, for the pace it is used at."""
    return {'5h':5*3600.0,'weekly':7*86400.0}.get(window.get('window'))


def gemini_subscription_lines(data):
    """Gemini 订阅: the quota Antigravity's app shows, asked of it on this computer (swiftbar_antigravity). Gemini's
    five-hour and weekly limits, then Claude's with GPT's; with the app closed the last figures stay, marked with when
    they were read, and a window past its reset reads as filled again."""
    service=catalog.BY_KEY['gemini-subscription']
    payload=data.get('gemini_subscription') or {};error=data.get('gemini_subscription_error')
    closed=error==antigravity.NOT_RUNNING;failed=refresh_failed(error) and not closed
    windows=gemini_windows(payload,time.time());read_at=payload.get('_fetchedAt')
    # The row's own figure is Gemini's: its own windows' tightest; Claude's with GPT's are a separate allowance.
    own=[w for w in windows if w.get('group')=='gemini'] or windows
    most=max((100-w.get('remaining',0) for w in own),default=None)
    # 本周已用: Gemini's own week, when it was read.
    week=next((100-w.get('remaining',0) for w in windows if w.get('group')=='gemini' and w.get('window')!='5h'),None)
    headline=headline_used(week,most);most=headline[0] if headline else None
    present=connection_ready('gemini-subscription')
    if headline and closed:badge='%s · 截至 %s'%(headline[1],snapshot_time(read_at or 0))
    elif headline:badge=headline[1]
    elif closed or not present:badge='打开 Antigravity 后显示' if present or antigravity_app() else '未发现 Antigravity'
    else:badge='待同步'
    rows=[item(service.label,badge=with_failure(badge,bool(windows),failed),panelgauges=gauges(gemini_bars_marked(windows),closed or failed),
               **brand_icon('gemini-subscription'),
               panelusagelevel=usage_level(most,closed or failed) if windows else None),
          item('来源 · Antigravity 本机额度',level=1,color=MUTED,size=10)]
    for w in windows:
        used=100-w.get('remaining',0)
        rows.append(item(gemini_window_name(w),badge=used_text(used),level=1,panelusagelevel=usage_level(used,closed or failed),
                         paneldetail=window_detail(used,w.get('resetsAt'),gemini_span(w),read_at,closed or failed)))
    if closed and read_at:rows.append(item('更新时间',badge=freshness(payload),paneldetail='Antigravity 没开，打开后更新',color=MUTED,size=10,level=1))
    elif closed or not present:rows.append(item('打开 Antigravity 后更新' if present else '装好 Antigravity 并登录后显示额度',level=1,color=MUTED,size=10))
    else:rows.append(refresh_row('gemini-subscription',payload,error))
    app=antigravity_app()
    if app:rows.append(item('打开 Antigravity',level=1,sfimage='macwindow',href='file://'+urllib.parse.quote(app)))
    rows.append(item('打开订阅管理',level=1,sfimage='arrow.up.right',href=service.url))
    return rows


RANGES={'today':'今天','yesterday':'昨天','24h':'近 24 小时','7d':'近 7 天','30d':'近 30 天','week':'本周','month':'本月','all':'全部'}
# For 全部, the heatmap shows up to the last 360 days (twelve rows of 30, the same width as 近 30 天): with the
# usage archive, a year of history stays even after the tools clean their logs up.
HEATMAP_DAYS=360
HEATMAP_ROW=30

def usage_now():
    from zoneinfo import ZoneInfo
    return datetime.now(local_zone())

def selected_range():
    value=DESKTOP.selected_range() if DESKTOP is not None else read_cache('view-range').get('range','today')
    return value if value in RANGES else 'today'

def range_bounds(key,now=None):
    now=now or usage_now();day=now.replace(hour=0,minute=0,second=0,microsecond=0)
    # Yesterday ends just before midnight: every reader counts both ends, and midnight belongs to today.
    if key=='yesterday':return (day-timedelta(days=1)).timestamp(),math.nextafter(day.timestamp(),-math.inf)
    # The last 24 hours are 86,400 seconds back from this moment, whatever the clocks did: a wall-clock day back is 23
    # or 25 hours on the day a zone changes its clocks. The calendar ranges below keep the zone's days.
    if key=='24h':return now.timestamp()-86400,now.timestamp()
    start={'today':day,'7d':day-timedelta(days=6),
           '30d':day-timedelta(days=29),'week':day-timedelta(days=day.weekday()),
           'month':day.replace(day=1),'all':None}[key]
    return (start.timestamp() if start else 0),now.timestamp()

def range_options(key=None):
    key=key or selected_range()
    return [{'label':label,'action':['set-range',value],'checked':value==key,'children':[]} for value,label in RANGES.items()]

def usage_window(start,end):
    query=urllib.parse.urlencode({'range':'all','since':int(start*1000),'until':int(end*1000)})
    value,error=request('/api/usage?'+query,timeout=12)
    if error or not isinstance(value,dict) or value.get('error'):raise RuntimeError('OpenCodex 用量读取失败')
    return value

def ocx_range_usage(key,now):
    start,end=range_bounds(key,now)
    payload=usage_window(start,end)
    if key in SHORT_RANGES:
        minutes=1 if key=='today' else 60
        # The timeline counts back from now, so 48 hours always reach yesterday's midnight.
        timeline,error=request('/api/usage/timeline?hours=%d&bucketMinutes=%d&metric=total&aggregation=sum'%(48 if key=='yesterday' else 24,minutes),timeout=12)
        if error or not isinstance(timeline,dict) or timeline.get('truncated'):payload['chartUnavailable']=True;return payload
        begin=int(start//3600)*3600;last=int(end//3600)*3600
        buckets={begin+i*3600:0 for i in range(int((last-begin)//3600)+1)}
        activity=[]
        for series in timeline.get('series',[]):
            for i,value in enumerate(series.get('points',[])):
                stamp=timeline['start']+i*timeline['bucketSeconds']
                bucket=int(stamp//3600)*3600
                if start<=stamp<=end and float(value or 0)>0:activity.append(stamp)
                if bucket in buckets:buckets[bucket]+=float(value or 0)
        # Timeline is hour-aligned. Query both partial edges with the exact same bounds as the totals.
        for stamp in set((begin,last)):
            lo=max(start,stamp);hi=min(end,stamp+3600-0.001)
            if lo!=stamp or stamp==last or stamp<timeline['start']:
                buckets[stamp]=usage_window(lo,hi)['summary']['totalTokens']
        payload['hours']=[{'timestamp':stamp,'totalTokens':value} for stamp,value in sorted(buckets.items())]
        if key=='today' and any(buckets.values()):
            payload['firstActivityAt']=min(activity) if activity else max(start,int(end//60)*60)
        payload['chartIncomplete']=bool(timeline.get('missingMeasurements'))
    elif key in HOURLY_RANGES:
        # The chart goes by day here; these hours only fill the heatmap, so a failed read leaves just that short.
        timeline,error=request('/api/usage/timeline?hours=168&bucketMinutes=60&metric=total&aggregation=sum',timeout=12)
        if not error and isinstance(timeline,dict) and not timeline.get('truncated'):
            buckets={}
            for series in timeline.get('series',[]):
                for i,value in enumerate(series.get('points',[])):
                    stamp=timeline['start']+i*timeline['bucketSeconds']
                    if start<=stamp<=end:buckets[int(stamp//3600)*3600]=buckets.get(int(stamp//3600)*3600,0)+float(value or 0)
            payload['hours']=[{'timestamp':stamp,'totalTokens':value} for stamp,value in sorted(buckets.items())]
    return payload

def magpie_price(event):
    model=sources.normalize_model(event['model'])
    if model.startswith('claude-'):
        # Gemini's Antigravity requests come without one-hour writes or fast mode: none of either.
        one_hour=event.get('write1h',0)
        return claude_price(model,(event['input'],event['output'],event['writes']-one_hour,one_hour,event['cached']),
                            speed='fast' if event.get('fast') else 'standard')
    # Codex's own reviewer (codex-auto-review) bills as a GPT model too.
    if model.startswith(('gpt-','o1','o3','o4','codex-')):
        cost=sources.codex_cost(dict(event,model=model))
        if cost is not None:return cost
    return sources.model_cost(event)


# How Magpie's clients read on the card: the homepage's names where the plugin has a card for them.
MAGPIE_CLIENT_NAMES = {'codex':'ChatGPT', 'claude':'Claude Code', 'claude-code':'Claude Code', 'claude-desktop':'Claude',
                       'opencode':'OpenCode', 'dsh':'DeepSeek Harness', 'gemini':'Gemini CLI', 'gemini-cli':'Gemini CLI',
                       'agy':'Antigravity', 'antigravity':'Antigravity', 'pi':'Pi', 'cursor':'Grok Build', '':'未标注'}

def client_rows(clients):
    """A gateway's clients by their share of its tokens, largest first; one name per client."""
    merged={}
    for row in clients or []:
        name=MAGPIE_CLIENT_NAMES.get(str(row.get('agent') or ''),str(row.get('agent')))
        merged[name]=merged.get(name,0)+max(0.0,float(row.get('totalTokens') or 0))
    total=sum(merged.values())
    return [{'name':name,'tokens':tokens,'share':tokens/total} for name,tokens in sorted(merged.items(),key=lambda item:-item[1]) if tokens>0] if total else []

# The clients Magpie names in its log whose own records the plugin reads as well. Its other clients
# (pi, Antigravity, Cline…) are not read here, so their requests are counted from Magpie alone.
MAGPIE_AGENTS = {'codex':('codex',), 'claude':('claude','claude-code','claude-desktop'), 'opencode':('opencode',),
                 'deepseek-harness':('dsh',), 'gemini':('gemini','gemini-cli'), 'cursor':('cursor',)}

def gateway_logs(enabled, start, end):
    """What each selected gateway logged, read once per refresh: None when its log can't be read here."""
    logs={}
    if 'opencodex' in enabled:
        log=ocx_request_log()
        try:logs['OpenCodex']=sources.gateway_requests(log,CACHE_DIR,start,end) if log else None
        except (OSError,ValueError,sources.sqlite3.Error):logs['OpenCodex']=None
    log=os.path.join(source_path('magpie'),'usage.jsonl')
    if 'magpie' in enabled and os.path.isfile(log):
        try:logs['Magpie']=sources.gateway_requests(log,CACHE_DIR,start,end,'magpie')
        except (OSError,ValueError,sources.sqlite3.Error):pass
    return logs


def gateway_carriers(source, logs):
    """Gateways that may have carried this source's requests as well, with what they logged. Each gateway
    can serve several harnesses, and one can sit behind the other, so every selected source is checked
    against every other selected gateway; Summary counts such a request once, from the gateway."""
    carriers=[]
    if 'OpenCodex' in logs and source!='opencodex':
        # OpenCodex names its client only now and then, so any selected source's requests may be in its log.
        # Without the log, the local ChatGPT card defers to the proxy; others keep telling sessions by provider name.
        if logs['OpenCodex'] is not None:carriers.append(('OpenCodex',sources.requests_from(logs['OpenCodex'])))
        elif source=='codex':carriers.append(('OpenCodex',None))
    if 'Magpie' in logs and source in MAGPIE_AGENTS:
        carriers.append(('Magpie',sources.requests_from(logs['Magpie'],MAGPIE_AGENTS[source])))
    return carriers


def collect_range(source,key,now,start,end,logs,enabled):
    """One tool's figures for one range."""
    try:
        if source=='opencodex':
            return ocx_range_usage(key,now) if ocx_configured() else {'error':'未配置 OpenCodex'}
        carriers=gateway_carriers(source,logs)
        # Cursor's calls never pass a gateway; only the ones it reported to Magpie are in a gateway's log.
        if source=='cursor':return cursor_range_usage(start,end,now,[c for c in carriers if c[0]=='Magpie'])
        if source=='claude':
            value,error=claude_usage_live(range_key=key,now=now,carriers=carriers)
            return value or {'error':'未找到 Claude 用量记录'}
        root=source_path(source)
        if not root:return {'error':'请选择记录目录'}
        kept=usage_archive(source,root)
        if source=='magpie':return sources.jsonl_usage(source,root,CACHE_DIR,start,end,now.tzinfo,carriers=carriers,price=magpie_price,archive=kept)
        if source=='gemini':return sources.gemini_usage(root,CACHE_DIR,start,end,now.tzinfo,'opencodex' in enabled,carriers,kept,price=magpie_price)
        if source=='opencode':return sources.opencode_usage(root,start,end,now.tzinfo,'opencodex' in enabled,carriers)
        return sources.jsonl_usage(source,root,CACHE_DIR,start,end,now.tzinfo,'opencodex' in enabled,carriers,archive=kept)
    except Exception:return {'error':'记录暂不可用'}


# The cache of a tool's month read for 本月回本 alone (payback_month), by the tool's key.
PAYBACK_MONTH='payback-month-'


def payback_month(source):
    """This month of a tool that isn't on the homepage, for a subscription's 本月回本: read on its own every ten
    minutes, never a card or part of Summary. A tool on the homepage is weighed from the month's own figures."""
    def load():
        now=usage_now();start,end=range_bounds('month',now)
        return {'range':'month','start':start,'end':end,source:collect_range(source,'month',now,start,end,{},[source])},None
    return cached_fetch(PAYBACK_MONTH+source,load,600)


def payback_sources():
    """The tools a subscription with a price written down is weighed against (本月回本) that aren't on the homepage,
    so the month's own figures don't have them: each is read on its own."""
    prices=view_settings()['subscriptionPrices'];found=[]
    for subscription,source in catalog.SUBSCRIPTION_USAGE.items():
        if subscription in prices and module_enabled(subscription) and not module_enabled(source) and source not in found:found.append(source)
    return found


def range_usage_cached(key=None,ttl=None):
    key=key or selected_range();name=range_cache_name(key)
    def load():
        now=usage_now();start,end=range_bounds(key,now)
        enabled=[k for k in preferences.USAGE if module_enabled(k)]
        def collect(source):return collect_range(source,key,now,start,end,logs,enabled)
        bundle={'range':key,'start':start,'end':end}
        logs=gateway_logs(enabled,start,end)
        record=read_cache(name);previous=record.get('payload') or {}
        with ThreadPoolExecutor(max_workers=max(1,len(enabled))) as pool:
            pending={source:pool.submit(collect,source) for source in enabled}
            for source,future in pending.items():
                result=future.result();last=previous.get(source) or {}
                # The bundle is rewritten on every read, so each source keeps the time of its own last good read;
                # figures kept after a failure must not look just updated.
                if result.get('error') and last.get('summary'):
                    bundle[source]=dict(last,refreshError=result['error'],readAt=last.get('readAt') or record.get('fetchedAt'))
                else:bundle[source]=result if result.get('error') else dict(result,readAt=time.time())
        return bundle,None
    return cached_fetch(name,load,refresh_ttl(60) if ttl is None else ttl)


def cursor_range_usage(start,end,now,carriers=None):
    """Cursor's records live on cursor.com: read only after the user turns it on. Every range shares one store of
    the account's events, so switching ranges reads nothing new unless a range reaches further back, and a
    refresh asks only for the minutes since the last read, at most every five minutes."""
    if not view_settings()['cursorUsage']:return {'error':'未开启用量读取'}
    name='cursor_usage_events';held=read_cache(name).get('payload') or {}
    number=lambda value:isinstance(value,(int,float)) and not isinstance(value,bool)
    covered=number(held.get('from')) and held['from']<=start
    # Due when the store ends more than five minutes before this range does; yesterday's range never is.
    fresh=covered and number(held.get('through')) and end-held['through']<refresh_ttl(300)
    def load():
        try:return cursor.refresh(held,HOME,start,now.timestamp(),keychain=view_settings()['cursorKeychain']),None
        except cursor.CursorError as exc:return None,(0,str(exc),None)
    payload,error=cached_fetch(name,load,refresh_ttl(300) if fresh else 0)
    # A failed read reports the reason; the range bundle keeps the last good figures with their own time.
    if error or not payload or not isinstance(payload.get('events'),list) or not (number(payload.get('from')) and payload['from']<=start):
        return {'error':str(error[1]) if error else '用量记录暂不可用'}
    # The events themselves are kept, so matching them against Magpie's log stays current between reads.
    return cursor.tally((payload['events'],payload.get('complete',True),payload.get('login')),start,end,now.tzinfo,carriers)


def opencodex_endpoint(name):
    path,auth=OPENCODEX_ENDPOINTS[name]
    value,error=request(path,timeout=1.5 if name=='healthz' else 3.0,auth=auth)
    # /readyz answers 503 while starting, with the real state in its body.
    if name=='ready' and error and isinstance(error[2],dict):return error[2],None
    return value,error


def opencodex_refresh():
    health,error=cached_fetch('healthz',lambda:opencodex_endpoint('healthz'),refresh_ttl(EXTERNAL_TTLS['healthz']))
    if error or not isinstance(health,dict):return
    names=[name for name in OPENCODEX_ENDPOINTS if name!='healthz']
    with ThreadPoolExecutor(max_workers=len(names)) as pool:
        for future in [pool.submit(cached_fetch,name,lambda name=name:opencodex_endpoint(name),refresh_ttl(EXTERNAL_TTLS[name])) for name in names]:
            future.result()


def ttl_for(name):
    if name.startswith(PAYBACK_MONTH):return 600
    return EXTERNAL_TTLS.get(name) or KEY_TTLS[name.split('@')[0]]


def loader_due(name):
    if name=='claude_subscription' and claude_retry_pending():
        return time.time()>=read_cache(name).get('retryAt',0)
    if name=='service_status':
        record=read_cache(name)
        return cache_due(record,refresh_ttl(status_lifetime(record.get('payload'))))
    if name!='opencodex':return cache_due(read_cache(name),refresh_ttl(ttl_for(name)))
    health=read_cache('healthz')
    if cache_due(health,refresh_ttl(EXTERNAL_TTLS['healthz'])):return True
    # While the service is down, its other endpoints wait for the next health retry.
    if health.get('error') or not health.get('payload'):return False
    return any(cache_due(read_cache(name),refresh_ttl(EXTERNAL_TTLS[name])) for name in OPENCODEX_ENDPOINTS)


def external_loaders():
    loaders={}
    if module_enabled('opencodex') and ocx_configured():loaders['opencodex']=opencodex_refresh
    if module_enabled('opencodex') and ocx_configured():loaders['badge']=update_status_cached
    if module_enabled('deepseek') and default_ready('deepseek'):loaders['provider_quotas']=provider_quotas_cached
    if module_enabled('komari') and KOMARI_BASE_URL:loaders['komari']=komari_snapshot
    if module_enabled('updates') and live_app_update_ids():loaders['app_updates']=app_updates_cached
    if os.environ.get('OCX_SELF_UPDATES')!='0':loaders['self_update']=lambda:cached_fetch('self_update',self_update_load,EXTERNAL_TTLS['self_update'])
    if module_enabled('claude-subscription'):loaders['claude_subscription']=claude_subscription_cached
    for source in payback_sources():loaders[PAYBACK_MONTH+source]=lambda source=source:payback_month(source)
    if module_enabled('sessions'):loaders['sessions']=sessions_cached
    # The yuan rate is read only once 人民币 is chosen without a rate of the user's own.
    if view_settings()['currency']=='CNY' and not view_settings()['cnyRate']:
        loaders['exchange_rate']=lambda:cached_fetch('exchange_rate',exchange_rate_load,EXTERNAL_TTLS['exchange_rate'],retry=3600)
    pages=status_pages()
    if pages:
        def load_status():
            previous=read_cache('service_status').get('payload') or {}
            return cached_fetch('service_status',lambda:(service_status.merged(previous,service_status.read_all(pages,VERSION)),None),status_lifetime(previous))
        loaders['service_status']=load_status
    if module_enabled('cursor-subscription') and view_settings()['cursorUsage']:
        def load_cursor_plan():
            try:return cursor.plan(HOME,keychain=view_settings()['cursorKeychain']),None
            except cursor.CursorError as exc:return None,(0,str(exc),None)
        loaders['cursor_subscription']=lambda:cached_fetch('cursor_subscription',load_cursor_plan,refresh_ttl(EXTERNAL_TTLS['cursor_subscription']))
    # Asked of Antigravity's app on this computer, every minute while it runs; with it closed only its note is read.
    if module_enabled('gemini-subscription') and antigravity.present(HOME):loaders['gemini_subscription']=lambda:cached_fetch('gemini_subscription',lambda:antigravity.quota(HOME),EXTERNAL_TTLS['gemini_subscription'])
    if module_enabled('qoder-subscription'):loaders['qoder_subscription']=lambda:cached_fetch('qoder_subscription',lambda:(qoder.snapshot(HOME) or {'empty':True},None),EXTERNAL_TTLS['qoder_subscription'])
    # Each read starts the ChatGPT client's app-server, so a failing client waits its normal interval, not a minute.
    if module_enabled('chatgpt') and chatgpt_source()=='client' and chatgpt_configured():loaders['chatgpt']=lambda:cached_fetch('chatgpt',lambda:(sources.chatgpt_account(codex_binary(),home=chatgpt_home()),None),EXTERNAL_TTLS['chatgpt'],retry=EXTERNAL_TTLS['chatgpt'])
    for key in ACCOUNT_SOURCES:
        if module_enabled(key) and default_ready(key):loaders[key]=lambda key=key:cached_fetch(key,lambda:(accounts.account(key),None),EXTERNAL_TTLS[key])
    loaders.update(named_key_loaders())
    return loaders


def named_key_loaders():
    loaders={}
    for provider,ttl in KEY_TTLS.items():
        if not module_enabled(provider):continue
        for entry in named_keys(provider):
            name=provider+'@'+entry['id']
            load=lambda provider=provider,entry=entry:(accounts.account(provider,key=keystore.secret(STATE_DIR,provider,entry['id']),options=entry['options']),None)
            loaders[name]=lambda name=name,load=load,ttl=ttl:cached_fetch(name,load,ttl)
    return loaders


# Only these visible resources can request an immediate read from a flyout.
RESOURCE_CACHES={'deepseek':'provider_quotas','chatgpt':'chatgpt','grok':'grok','minimax':'minimax','kimi-api':'kimi-api','qoder-api':'qoder-api','claude-api':'claude-api','komari':'komari','updates':'app_updates','claude-subscription':'claude_subscription','qoder-subscription':'qoder_subscription','cursor-subscription':'cursor_subscription','gemini-subscription':'gemini_subscription','opencodex':'opencodex','sessions':'sessions'}

def resource_cache_names(source,loaders):
    if source=='opencodex':
        return list(OPENCODEX_ENDPOINTS) if 'opencodex' in loaders else []
    if source=='chatgpt' and chatgpt_source()=='proxy':
        return ['healthz','quota','accounts','active'] if 'opencodex' in loaders else []
    if source=='updates':
        return [name for name in ('app_updates','badge') if name in loaders]
    name=RESOURCE_CACHES.get(source)
    return [key for key in loaders if key==name or key.startswith(source+'@')] if name else []

def refresh_resource(source):
    if source not in RESOURCE_CACHES or not module_enabled(source):raise ValueError('invalid resource')
    names=resource_cache_names(source,external_loaders())
    if not names:return
    checks=read_cache('resource-checks');now=time.time();last=checks.get(source,0)
    if isinstance(last,(int,float)) and 0<=now-last<5:return
    checks[source]=now;checks['schema']=1;write_json_cache(cache_path('resource-checks'),checks)
    invalidate_caches(names)
    schedule_background_refresh()

def refresh_now(source):
    """立即刷新 on a page: its source read again now, back once the reading is in (or failed), so the row turns until
    then. A refresh already under way is waited for first."""
    if source not in RESOURCE_CACHES or not module_enabled(source):raise ValueError('invalid resource')
    names=resource_cache_names(source,external_loaders())
    if not names:return
    os.makedirs(CACHE_DIR,mode=0o700,exist_ok=True)
    with open(os.path.join(CACHE_DIR,'refresh.lock'),'a') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX)
        invalidate_caches(names)
        loaders=external_loaders()
        # OpenCodex's endpoints (its ChatGPT accounts' among them) are all read by its one loader.
        wanted={name for name in names if name in loaders}|({'opencodex'} if 'opencodex' in loaders and any(n in OPENCODEX_ENDPOINTS for n in names) else set())
        with ThreadPoolExecutor(max_workers=4) as pool:
            for future in [pool.submit(loaders[name]) for name in sorted(wanted)]:future.result()
        # As after the background's reads: a window this reading put past the line is said now, not at the next round.
        after_reads()
    refresh_swiftbar()


def after_reads():
    """What follows a round of reads (the background's, or 立即刷新's): OpenCodex's own update, the update and usage
    notices from what was read."""
    if (DESKTOP is None or DESKTOP.local_proxy(BASE)) and ocx_configured() and (
            module_enabled('opencodex') or auto_update_state().get('status')=='running'):
        auto_update_opencodex()
    if module_enabled('updates'):notify_app_updates(update_rows({}))
    check_usage_alerts()


def refresh_swiftbar():
    if MAC_APP or DESKTOP is not None:return
    try:subprocess.run(['/usr/bin/open','-g','swiftbar://refreshplugin?name='+urllib.parse.quote(SWIFTBAR_NAME)],capture_output=True,timeout=4)
    except (OSError,subprocess.SubprocessError):pass


def pricing_due(now=None):
    if os.environ.get('OCX_PRICING_UPDATES')=='0':return False
    now=time.time() if now is None else now
    return not 0<=now-read_cache('pricing-check').get('checkedAt',0)<86400


def refresh_pricing(now=None):
    """Once a day: a plain GET for each table, no cookies or identifiers. Only a valid table
    newer than the one in use is kept; OCX_PRICING_UPDATES=0 in config.local.sh turns this off."""
    if not pricing_due(now):return
    write_json_cache(cache_path('pricing-check'),{'schema':1,'checkedAt':time.time() if now is None else now})
    for name in PRICING_TABLES:
        try:
            req=urllib.request.Request(PRICING_URL+name,headers={'User-Agent':'Starmeter/'+VERSION,'Accept':'application/json'})
            with open_public(req, timeout=10) as response:body=response.read(4*1024*1024+1)
            if len(body)>4*1024*1024:continue
            data=json.loads(body.decode('utf-8'))
        except (OSError,ValueError):continue
        if sources.valid_pricing(name,data) and sources.committed(data)>sources.committed(sources.pricing(name)):
            write_json_cache(os.path.join(sources.PRICING_OVERRIDE,name),data);sources.PRICING.pop(name,None)


# A reading older than this is not current enough to alert on, or to clear an alert.
FRESH_READING=900


def reading_current(payload,error):
    return bool(payload) and not refresh_failed(error) and time.time()-(payload.get('_fetchedAt') or 0)<=FRESH_READING


def proxy_quota_error(data):
    """While OpenCodex is unreachable its account quota isn't being read, whatever that cache says."""
    health=data.get('healthz_error')
    return health if refresh_failed(health) else data.get('quota_error')


def alert_windows(data):
    """Every subscription window the homepage shows, as the usage alerts read it. A window whose share left is unknown
    (missing, null) is no reading, not a full one (QUOTA-ALERT-1)."""
    out=[]
    known=known_share
    moment=time.time()
    def add(source,name,window,used,resets_at,span,current):
        # A window past its reset has filled again: what was read of it is gone, so it neither alerts nor stands in the
        # menu bar's share (the homepage leaves ChatGPT's and MiniMax's out the same way).
        if isinstance(resets_at,(int,float)) and not isinstance(resets_at,bool) and resets_at<=moment:return
        out.append({'id':source+'|'+window,'name':name,'window':window,'used':float(used),'resetsAt':resets_at,'span':span,'current':current})
    if module_enabled('claude-subscription'):
        payload=data.get('claude_subscription') or {}
        current=not payload.get('fetchError') and not refresh_failed(data.get('claude_subscription_error')) and not claude_usage_stale(payload)
        for w in payload.get('windows') or []:
            try:resets=parse_iso(w['resetsAt']).timestamp() if w.get('resetsAt') else None
            except (ValueError,TypeError,OverflowError):resets=None
            add('claude-subscription','Claude 订阅',w['label'],w['used'],resets,claude_span(w),current)
    if module_enabled('chatgpt') and chatgpt_source()=='proxy':
        current=reading_current(data.get('quota'),proxy_quota_error(data))
        for name,used,_ in account_usage(data):
            if used is not None:add('chatgpt-account','ChatGPT 订阅',name,used,None,None,current)
    elif module_enabled('chatgpt'):
        payload=data.get('chatgpt') or {};current=reading_current(payload,data.get('chatgpt_error'))
        for w in filter(known,payload.get('windows') or []):
            label=chatgpt_window_label(w)
            add('chatgpt','ChatGPT 订阅',label[len('ChatGPT · '):] if label.startswith('ChatGPT · ') else label,
                100-w['remaining'],w.get('resetsAt'),(w.get('minutes') or 0)*60 or None,current)
    if module_enabled('minimax'):
        payload=data.get('minimax') or {};current=reading_current(payload,data.get('minimax_error'))
        for w in filter(known,payload.get('windows') or []):add('minimax','MiniMax 订阅',w['name'],100-w['remaining'],w.get('resetsAt'),minimax_span(w),current)
    if module_enabled('gemini-subscription'):
        payload=data.get('gemini_subscription') or {};current=reading_current(payload,data.get('gemini_subscription_error'))
        for w in filter(known,gemini_windows(payload,time.time())):
            add('gemini-subscription','Gemini 订阅',gemini_window_name(w),100-w['remaining'],w.get('resetsAt'),gemini_span(w),current)
    if module_enabled('qoder-subscription'):
        # The App writes its summary only when the user opens Credits usage; past 10 minutes it isn't current.
        payload=data.get('qoder_subscription') or {};current=time.time()-(payload.get('observedAt') or 0)<=600
        for field,window in (('plan','套餐 Credits'),('addOn','加购 Credits')):
            part=payload.get(field)
            if isinstance(part,dict) and part.get('total'):
                add('qoder-subscription','Qoder 订阅',window,100*part['used']/part['total'],payload.get('resetsAt') if field=='plan' else None,None,current)
    if module_enabled('cursor-subscription') and view_settings()['cursorUsage']:
        payload=data.get('cursor_subscription') or {}
        if payload.get('percent') is not None:
            end,start=payload.get('cycleEnd'),payload.get('cycleStart')
            add('cursor-subscription','Grok Build 订阅','本周期',payload['percent'],end,end-start if end and start else None,reading_current(payload,data.get('cursor_subscription_error')))
    return out


def alert_balances(data):
    """One balance per account of each balance API, with the line set for its currency (None turns it off)."""
    out=[];lines=view_settings()['balanceAlerts']
    for provider in catalog.BALANCE_APIS:
        if not module_enabled(provider):continue
        counted=counted_values([v for v in api_values(provider,data)[1] if v.get('kind')=='balance'])
        for v in counted:
            out.append({'id':provider+'|'+':'.join(v['account']),'name':catalog.BY_KEY[provider].label+(' · '+v['label'] if len(counted)>1 else ''),
                        'amount':v['amount'],'currency':v['currency'],'line':lines.get(provider+'|'+v['currency']),
                        'current':not v.get('failed') and time.time()-(v.get('at') or 0)<=FRESH_READING})
    return out


def alert_clock(at):
    # The service often returns xx:59:59.999 for an xx:00 reset.
    when=datetime.fromtimestamp(at+30,local_zone());days=(when.date()-datetime.now(local_zone()).date()).days
    clock=when.strftime('%H:%M')
    if days<=0:return clock
    if days==1:return '明天 '+clock
    if days<7:return '周'+'一二三四五六日'[when.weekday()]+' '+clock
    return '%d月%d日 %s'%(when.month,when.day,clock)


def alert_notice(alert):
    """(subtitle, body) of one alert's notification; the title is always Starmeter."""
    if alert['kind']=='balance':
        return '余额提醒','%s 余额 %s，已低于提醒线 %s'%(alert['name'],money_text(alert['amount'],alert['currency']),money_text(alert['line'],alert['currency']))
    reset='，%s 重置'%alert_clock(alert['resetsAt']) if alert.get('resetsAt') else ''
    used='%g%%'%round(alert['used'])
    if alert['kind']=='renews':return '重置提醒','%s · %s 只用了 %s%s，记得用掉'%(alert['name'],alert['window'],used,reset)
    return '用量提醒','%s · %s 已用 %s%s'%(alert['name'],alert['window'],used,reset)


def post_notice(subtitle,body):
    if MAC_APP:
        if read_cache('notifications-enabled').get('allowed') is not True:return False
        path=cache_path('notice-'+uuid.uuid4().hex)
        write_json_cache(path,{'subtitle':subtitle,'body':body})
        return os.path.isfile(path)
    if DESKTOP is not None:return DESKTOP.notice(subtitle,body)
    url='swiftbar://notify?'+urllib.parse.urlencode({'plugin':SWIFTBAR_NAME,'title':PRODUCT,'subtitle':subtitle,'body':body,
         'href':'swiftbar://refreshplugin?name='+urllib.parse.quote(SWIFTBAR_NAME)})
    try:return subprocess.run(['/usr/bin/open','-g',url],capture_output=True,timeout=5).returncode==0
    except (OSError,subprocess.TimeoutExpired):return False


def check_usage_alerts():
    """Run by the background worker after its reads; only cached readings are looked at."""
    settings=view_settings()
    if not (settings['usageAlert'] or settings['resetReminder'] or settings['balanceAlerts']):return
    data=cached_data();marks=alerts.load(STATE_DIR)
    due=alerts.due(alert_windows(data),alert_balances(data),marks,settings['usageAlert'],settings['resetReminder'],time.time())
    # Only a notice that went out is marked; one that failed, or past the few sent at once, is due again next run.
    for alert in due[:alerts.AT_ONCE]:
        if post_notice(*alert_notice(alert)):alerts.told(marks,alert)
    alerts.save(STATE_DIR,marks)


def usage_ranges_due():
    """The selected range, when its figures are due; the heatmap is drawn from the same figures. This month too,
    every ten minutes, while a subscription's price is written down: its sidebar weighs the month against it."""
    key=selected_range()
    due=[key] if cache_due(read_cache(range_cache_name(key)),refresh_ttl(60)) else []
    weighed=[k for k in view_settings()['subscriptionPrices'] if module_enabled(k) and module_enabled(catalog.SUBSCRIPTION_USAGE[k])]
    if weighed and key!='month' and cache_due(read_cache(range_cache_name('month')),refresh_ttl(600)):due.append('month')
    # Today's estimate beside the star stays as current as the homepage would.
    if view_settings()['menuBar']=='cost' and key!='today' and cache_due(read_cache(range_cache_name('today')),refresh_ttl(60)):due.append('today')
    return due


def refresh_usage_range(wait=False):
    """Serialize access to the indexes, independently of the slower external refreshes."""
    os.makedirs(CACHE_DIR, mode=0o700, exist_ok=True)
    with open(os.path.join(CACHE_DIR, 'range-refresh.lock'), 'a') as lock:
        try:fcntl.flock(lock, fcntl.LOCK_EX | (0 if wait else fcntl.LOCK_NB))
        except BlockingIOError:return False
        due=usage_ranges_due()
        for key in due:range_usage_cached(key)
        return bool(due)


def refresh_live():
    """A pinned panel's tick: active sessions refreshed first, then the range on screen re-read from the local logs.
    Sources read over the network keep their own intervals. Sessions run even if range-refresh.lock is busy."""
    os.makedirs(CACHE_DIR, mode=0o700, exist_ok=True)
    if module_enabled('sessions'):
        sessions_cached(ttl=0)
    range_done = False
    with open(os.path.join(CACHE_DIR, 'range-refresh.lock'), 'a') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            range_usage_cached(selected_range(),ttl=0)
            range_done = True
        except BlockingIOError:
            pass
    return range_done


def background_refresh(wait=False):
    """One worker at a time, even when the menu is refreshed repeatedly."""
    try:
        os.makedirs(CACHE_DIR, mode=0o700, exist_ok=True)
        with open(os.path.join(CACHE_DIR, "refresh.lock"), "a") as lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | (0 if wait else fcntl.LOCK_NB))
            except BlockingIOError:
                return 0
            loaders = external_loaders()
            with ThreadPoolExecutor(max_workers=4) as pool:
                futures = [pool.submit(loader) for name, loader in loaders.items() if loader_due(name)]
                if usage_ranges_due():futures.append(pool.submit(refresh_usage_range))
                if pricing_due():futures.append(pool.submit(refresh_pricing))
                for future in futures:
                    future.result()
            after_reads()
            collect_cache_garbage()
        if futures:refresh_swiftbar()
        return 0
    except OSError:
        return 0


# Index generations in use; older generations, removed snapshots and stray temp files are dropped.
CURRENT_INDEXES = ('claude-app-usage-v6-', 'harness-v4-', 'harness-v7-codex-', 'harness-v6-qoder-', 'harness-v8-magpie-', 'harness-gemini-v6-', 'harness-gateway-v2-')
# Indexes a source outgrew, under a prefix the current ones still match.
RETIRED_INDEXES = ('harness-v7-magpie-', 'harness-v6-codex-', 'harness-v4-magpie-', 'harness-v6-magpie-', 'harness-v4-codex-', 'harness-v4-qoder-')
INDEX_FILE = re.compile(r'(?:claude-app-usage|claude-usage|harness)-.+\.sqlite3(?:-journal|-wal|-shm)?')
RETIRED_CACHES = ('startup.json', 'usage_today.json', 'usage_7d.json', *('cursor_usage_%s.json' % key for key in RANGES))

def collect_cache_garbage(now=None):
    """Hourly at most; only touches this plugin's private cache directory."""
    now=time.time() if now is None else now
    if 0<=now-read_cache('cache-cleanup').get('cleanedAt',0)<3600:return
    current='_'+range_cache_name().rsplit('_',1)[1]+'.json'
    try:entries=list(os.scandir(CACHE_DIR))
    except OSError:return
    for entry in entries:
        name=entry.name
        try:age=now-entry.stat(follow_symlinks=False).st_mtime
        except OSError:continue
        if ((INDEX_FILE.fullmatch(name) and (not name.startswith(CURRENT_INDEXES) or name.startswith(RETIRED_INDEXES))) or name in RETIRED_CACHES
                or (name.startswith('range_usage_') and (age>86400 or not name.endswith(current)))
                or (name.startswith('configured-sources-') and age>86400)
                or ((name.startswith('.cache-') or '.processing-' in name) and age>3600)):
            try:os.unlink(entry.path)
            except OSError:pass
    write_json_cache(cache_path('cache-cleanup'),{'schema':1,'cleanedAt':now})


def schedule_background_refresh():
    if DESKTOP is not None:
        DESKTOP.request_refresh('--background-refresh');return
    if any(loader_due(name) for name in external_loaders()) or usage_ranges_due():
        launch_background('--background-refresh')


def launch_background(mode):
    if MAC_APP:return  # The AppKit host coalesces refresh work in its own process queue.
    # The tests: a real background run would write into the folders a test is reading.
    if os.environ.get('STARMETER_NO_BACKGROUND'):return
    if DESKTOP is not None:
        DESKTOP.request_refresh(mode);return
    try:
        subprocess.Popen(["/bin/bash", "-p", PLUGIN, mode], stdin=subprocess.DEVNULL,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                         start_new_session=True, close_fds=True)
    except OSError:
        pass


def gather():
    """Rendering only reads caches; network and log reads run in the background worker."""
    schedule_background_refresh()
    return cached_data()


def cached_data():
    data = {}
    for name, ttl in EXTERNAL_TTLS.items():
        data[name], data[name + "_error"] = cache_result(read_cache(name), ttl)
    if not ocx_configured():
        data.update({name:None for name in OPENCODEX_ENDPOINTS},healthz_error=(0,'未配置 OpenCodex',None))
    for key in ACCOUNT_SOURCES:
        if not default_ready(key):data[key]=accounts.account(key);data[key+'_error']=None
    for name in named_key_loaders():
        data[name],data[name+'_error']=cache_result(read_cache(name),ttl_for(name))
    if not chatgpt_configured():data['chatgpt']={'state':'未找到 ChatGPT 客户端登录'};data['chatgpt_error']=None
    data["range_usage"],data["range_usage_error"]=cache_result(read_cache(range_cache_name()),refresh_ttl(60))
    # A new time range and its totals appear together; keep the previous range
    # visible until then, provided it belongs to the same sources and settings.
    if not data['range_usage'] and not refresh_failed(data['range_usage_error']):
        previous=(read_cache('panel-view').get('dashboard') or {}).get('rangeKey')
        if previous in RANGES and previous!=selected_range():
            last,error=cache_result(read_cache(range_cache_name(previous)),refresh_ttl(60))
            if last:
                data.update(range_usage=last,range_usage_error=error,displayed_range=previous)
    return data


def opencodex_pending(data):
    """True until the first background health check for this connection finishes."""
    return not data.get("healthz") and (data.get("healthz_error") or (0, "", None))[1] == PENDING_READ


def freshness(payload):
    ts = (payload or {}).get("_fetchedAt")
    if not ts:
        return "待同步"
    elapsed = max(0, int(time.time() - ts))
    if elapsed < 60:
        return "刚刚更新"
    if elapsed < 3600:
        return "%d 分钟前更新" % (elapsed // 60)
    if elapsed < 86400:
        return "%d 小时前更新" % (elapsed // 3600)
    return "%d 天前更新" % (elapsed // 86400)


def ready_state(data):
    """/readyz 未就绪时返回 503；后台读取时已把响应体里的真实状态作为数据缓存。"""
    return data.get("ready") or None


def deepseek_balance(data):
    """返回 DeepSeek 余额的显示文本和数值。"""
    reports = (data.get("provider_quotas") or {}).get("reports") or []
    for report in reports:
        if str(report.get("provider") or "").lower() != "deepseek":
            continue
        quota = report.get("quota") or {}
        for window in quota.get("customWindows") or []:
            label = str(window.get("label") or "")
            match = re.search(r"([¥$€£])\s*(-?[0-9][0-9,]*(?:\.[0-9]+)?)", label)
            if match:
                try:
                    number = float(match.group(2).replace(",", ""))
                    return "%s%.2f" % (match.group(1), number), number
                except ValueError:
                    pass
        return "未知", None
    return "", None


MENU_BAR_LABELS={'none':'只显示星星','cost':'今天的 API 估算','quota':'最紧张的订阅额度'}

def today_counted():
    """What Summary counts of today, source by source, and when today was read, or None until it has been read."""
    record=read_cache(range_cache_name('today'));bundle=record.get('payload') or {}
    if bundle.get('range')!='today':return None
    selected=[(k,label,bundle.get(k) or {}) for k,label,_ in preferences.MODULES if k in preferences.USAGE and module_enabled(k)]
    parts=summary_usage(selected)
    summaries=[parts[k]['usage']['summary'] for k,_,_ in selected
               if parts[k]['usage'] and parts[k]['usage'].get('summary') and not parts[k]['usage'].get('error')]
    at=record.get('fetchedAt')
    return (float(at) if isinstance(at,(int,float)) else 0.0),summaries


def devices_row():
    """Hub top-level settings page (synced folder, built-in WebDAV, and self-hosted Starmeter Hub). Merging the
    other computers' figures lives in the Rust engine only; this reference draws the page before any sync is set up."""
    return {'label':'Hub','symbol':'arrow.left.arrow.right',
            'children':[
                {'label':'支持同步文件夹、WebDAV（坚果云/Alist/NAS）或自建 Starmeter Hub 合并多台电脑用量，也可按单台查看；只同步工具、模型与用量数字','children':[]},
                {'label':'','separator':True,'children':[]},
                {'label':'同步文件夹','symbol':'folder','value':'未连接','children':[
                    {'label':'把各台电脑指向同一个 iCloud 云盘、Dropbox 或 OneDrive 目录，自动汇总用量','children':[]},
                    {'label':'','separator':True,'children':[]},
                    {'label':'选择同步文件夹…','symbol':'folder','action':['choose-sync-folder'],'children':[]},
                ]},
                {'label':'WebDAV 同步','symbol':'icloud','value':'未连接','children':[
                    {'label':'内置 WebDAV 客户端，支持坚果云、Alist、Nextcloud、NAS 等，无需本地挂载','children':[]},
                    {'label':'','separator':True,'children':[]},
                    {'label':'配置 WebDAV 同步…','symbol':'icloud','action':['configure-webdav'],'children':[]},
                ]},
                {'label':'自建 Hub','symbol':'server.rack','value':'未连接','children':[
                    {'label':'连接自建 Hub…','symbol':'server.rack','action':['configure-hub'],'children':[]},
                    {'label':'查看部署说明','symbol':'arrow.up.right','href':'https://github.com/timecatbit/starmeter/tree/main/docker/hub','children':[]},
                ]},
            ]}


def menu_bar_value(data=None):
    """The figure the user chose to show beside the star, or ''. Nothing about states or failures: those stay in the panel."""
    choice=view_settings()['menuBar']
    if choice=='cost':
        found=today_counted()
        if not found:return ''
        costs=[summary_cost_value(summary) for summary in found[1]]
        costs=[float(c) for c in costs if c is not None]
        if not costs:return ''
        unit=currency_unit(data) or {'symbol':'$','rate':1}
        total=sum(costs)*unit['rate'];return unit['symbol']+('%.2f'%total if total<100 else format(round(total),','))
    if choice=='quota' and data is not None:
        # The tightest window still current; a stale or failed reading is not a figure to keep in sight.
        used=[w['used'] for w in alert_windows(data) if w['current']]
        return '%d%%'%round(max(used)) if used else ''
    return ''

def title(data=None):
    """Keep the dashboard entry stable while any individual source reconnects."""
    # 18 points: the mark's dots fall on whole pixels there, a little under the system icons beside it.
    value=menu_bar_value(data) if data is not None else ''
    return item(value, tooltip="AI 用量面板", emojize="false", size=None, **logo_mark(18))


def account_quick_lines(data):
    """适合单层子菜单的账号快捷操作，不再制造第三级菜单。"""
    accounts = (data.get("accounts") or {}).get("accounts") or []
    active = data.get("active") or {}
    quotas = (data.get("quota") or {}).get("quotas") or {}
    pinned_id = active.get("pinnedAccountId")
    if not accounts:
        error = data.get("accounts_error")
        message = "账号读取失败" if error else "暂无可用账号"
        if error and error[0] in (401, 403):
            message = "管理接口未授权"
        return [item(message, color=WARN if error else MUTED)]

    lines = []
    current = None
    for row in accounts:
        account_id = row.get("id") or ""
        name = shorten(row.get("logLabel") or row.get("email") or account_id or "账号", 25)
        quota = quotas.get(account_id) or row.get("quota") or {}
        weekly = quota.get("weeklyPercent")
        quota_text = ""
        try:
            quota_text = " · " + used_text(weekly)
        except (TypeError, ValueError):
            pass

        if row.get("paused"):
            lines.append(item("启用 · " + name + quota_text, color=RANK,
                              **act("account-pause", account_id, "false")))
        elif account_id == pinned_id:
            current = row
            lines.append(item(name + quota_text, color=RANK, checked=True, panelradio="on"))
        else:
            # One active account at a time: the panel shows these rows as a radio group.
            lines.append(item(name + quota_text, color=RANK, panelradio="off",
                              **act("account-use", account_id)))

    if current is not None:
        lines.append(item("暂停当前账号", color=MUTED,
                          **act("account-pause", current.get("id") or "", "true")))
    return lines


def account_usage(data):
    """Weekly share already used by each ChatGPT account, as (name, percent or None, state)."""
    accounts = (data.get("accounts") or {}).get("accounts") or []
    quotas = (data.get("quota") or {}).get("quotas") or {}
    rows = []
    for index, row in enumerate(accounts, start=1):
        account_id = row.get("id") or ""
        quota = quotas.get(account_id) or row.get("quota") or {}
        try:
            used = min(100.0, max(0.0, float(quota.get("weeklyPercent"))))
        except (TypeError, ValueError):
            used = None
        label = row.get("logLabel") or row.get("email") or account_id or ("账号 %d" % index)
        state = " 暂停" if row.get("paused") else (" 需登录" if row.get("needsReauth") else "")
        rows.append((shorten(label, 14), used, state))
    return rows


def nest(lines, level=1):
    """把菜单行压平后缩进，确保整个插件最多只有两级菜单。"""
    prefix = "--" * level
    flattened = []
    for line in lines:
        if not line:continue
        if set(line)=={"-"}:
            separator=prefix+"---"
            if flattened and flattened[-1]!=separator:flattened.append(separator)
            continue
        while line.startswith("--"):
            line = line[2:]
        flattened.append(prefix + line)
    while flattened and flattened[-1]==prefix+"---":flattened.pop()
    return flattened


def komari_expiry(row):
    end = str(row.get("expired_at") or "")
    try:
        date = datetime.strptime(end[:10], "%Y-%m-%d").date()
        if date.year >= 2100:
            return "长期", None
        if date.year < 1970:
            return "未设置", None
        days = (date - datetime.now().date()).days
        return date.isoformat(), days
    except ValueError:
        return "未设置", None


EXCHANGE_RATE_URL='https://api.frankfurter.dev/v1/latest?base=USD&symbols=CNY'

def exchange_rate_load():
    """The day's ECB reference rate of the yuan to the dollar, from Frankfurter; only a User-Agent is sent."""
    req=urllib.request.Request(EXCHANGE_RATE_URL,headers={'User-Agent':'Starmeter/'+VERSION,'Accept':'application/json'})
    try:
        with open_public(req, timeout=10) as response:body=json.loads(response.read(16*1024))
        rate=(body.get('rates') or {}).get('CNY')
        if not preferences.exchange_rate(rate) or not isinstance(body.get('date'),str):raise ValueError('unexpected rate')
        return {'rate':float(rate),'date':body['date'][:10]},None
    except (OSError,ValueError,AttributeError) as exc:return None,(0,'汇率读取失败 · '+type(exc).__name__,None)


def currency_unit(data):
    """How API-equivalent estimates read: None for US dollars, else the yuan with its rate and where it came from.
    Until a rate is known, estimates stay in dollars rather than guess one."""
    settings=view_settings()
    if settings['currency']!='CNY':return None
    if settings['cnyRate']:return {'code':'CNY','symbol':'¥','rate':settings['cnyRate'],'note':'手动汇率 %.4f'%settings['cnyRate']}
    known=(data or {}).get('exchange_rate') or {}
    if not preferences.exchange_rate(known.get('rate')):return None
    return {'code':'CNY','symbol':'¥','rate':float(known['rate']),'note':'欧洲央行 %s 参考汇率 %.4f'%(known.get('date',''),float(known['rate']))}


def status_pages():
    """The status pages to read: none unless 服务状态 is on, then only those of the modules shown."""
    if not view_settings()['serviceStatus']:return []
    return sorted({page for module,page in service_status.MODULE_PAGES.items() if module_enabled(module)})


def status_lifetime(payload):
    """How long the status pages read last hold: none when a page now wanted isn't among them (a module just put on the
    homepage), so its status is read at once rather than shown as 待同步 for up to five minutes."""
    if any(page not in (payload or {}) for page in status_pages()):return 0
    return service_status.lifetime(payload)


def status_lines(key,data):
    """A subscription's or API's sidebar row for its service's status page, while 服务状态 is on."""
    page=service_status.MODULE_PAGES.get(key)
    if not page or not view_settings()['serviceStatus']:return []
    state=((data.get('service_status') or {}).get(page)) or {}
    name,_,link=service_status.PAGES[page]
    if not state:badge,light='待同步','unknown'
    elif state.get('error'):badge,light='读取失败','unknown'
    else:badge,light=(service_status.INDICATORS[state['indicator']] or '运行正常'),('ok' if state['indicator']=='none' else 'issue')
    # In trouble: what is wrong and a link to read about it, not just a word.
    if state.get('indicator') not in (None,'none') and not state.get('error'):
        detail,href=service_status.trouble(state) or state.get('description'),link
    elif state.get('error'):detail,href='状态页这次没读到，点开在浏览器里看',link
    else:detail,href=state.get('description'),link
    return [item(name+' 服务状态',level=1,badge=badge,href=href,panelstatus=light,paneldetail=detail)]


def session_prices():
    """A request's estimated cost for session detail, by tool, as the cards price it; None when unpriced."""
    def claude(model,usage):
        try:return claude_price(str(model or ''),claude_records.normalize(usage),usage.get('speed') if isinstance(usage.get('speed'),str) else 'standard')
        except (ValueError,TypeError):return None
    def chatgpt(model,usage):
        inputs=sources.number(usage.get('input_tokens'));cached=min(inputs,sources.number(usage.get('cached_input_tokens')))
        return sources.codex_cost(sources.metrics(model,inputs-cached,usage.get('output_tokens'),cached))
    return {'Claude':claude,'ChatGPT':chatgpt}


def sessions_cached(ttl=None):
    """Claude Code and Codex sessions running or waiting now; with the alert on, one that has just finished its turn is told of."""
    previous=(read_cache('sessions').get('payload') or {}).get('sessions')
    def load():
        now=time.time()
        # What each session cost in every range the panel can show; 全部 is the whole session's. Sessions are listed
        # from the earliest range's start.
        zone=local_zone();moment=datetime.fromtimestamp(now,zone)
        ranges=[(key,)+tuple(range_bounds(key,moment)) for key in RANGES if key!='all']
        found=live_sessions.active(claude_desktop.project_roots(HOME),chatgpt_home(),now,session_prices(),
                                   claude_desktop.session_settings(source_path('claude'),live_sessions.listed_since(ranges,now)),ranges,zone)
        if view_settings()['sessionAlerts']:
            for s in live_sessions.newly_waiting(previous,found,now)[:3]:
                post_notice('会话完成','%s · %s 这一轮已完成'%(s['tool'],session_name(s)))
        return {'sessions':found},None
    return cached_fetch('sessions',load,refresh_ttl(EXTERNAL_TTLS['sessions']) if ttl is None else ttl)


def session_name(s):
    """A session by the title its client gave it, by its project folder when it has none, else as an untitled chat
    (the card already wears its tool's logo)."""
    return s.get('title') or s.get('project') or '未命名对话'


def tool_name(name):
    """An MCP tool by its own name: mcp__<server>__update_plan reads as update_plan."""
    return (name.rsplit('__',1)[-1] or name) if name.startswith('mcp__') else name


def turn_lines(turns,unit=None,project=None,total=None):
    """A session's last turns under it, newest first: when it started, its tokens and estimated cost, then its
    requests and the tools it called. No prompt or reply text. The project folder, how many turns and what the whole
    session has cost (total) head the list. A turn that sent no request (stopped before the model answered) is left out."""
    turns=[t for t in turns or [] if t['requests']]
    if not turns:return []
    unit=unit or {'symbol':'$','rate':1}
    lines=[item(' · '.join(part for part in (project,'最近 %d 轮'%len(turns),total) if part),level=2,color=MUTED,size=11)]
    for t in turns:
        when=datetime.fromtimestamp(t['at']).strftime('%H:%M') if t.get('at') else '更早开始'
        priced=t['requests']>t['unpriced']
        cost=(('已知 ' if t['unpriced'] else '')+unit['symbol']+'%.2f'%(t['cost']*unit['rate'])) if priced else '费用待定价'
        named={}
        for name,count in t['tools'].items():named[tool_name(name)]=named.get(tool_name(name),0)+count
        tools=' · '.join('%s ×%d'%(name,count) for name,count in sorted(named.items(),key=lambda item:(-item[1],item[0]))[:4])
        detail='%d 次请求'%t['requests']+(' · '+tools if tools else ' · 未调用工具')+(' · %d 次未定价'%t['unpriced'] if t['unpriced'] else '')
        lines.append(item('%s · %s Token · %s'%(when,fmt_tokens(t['tokens']),cost),level=2,paneldetail=detail))
    return lines


def sessions_lines(data):
    """会话: how many Claude Code and Codex sessions are running or idle, each in the sidebar with what it has cost."""
    payload=data.get('sessions') or {};found=payload.get('sessions');error=data.get('sessions_error')
    selected=selected_range()
    # The sessions active in the range shown: a request in it, or a change in it (one that hasn't asked yet). 全部
    # lists every session read, the last month's.
    start,end=range_bounds(selected)
    def active_then(s):
        figure=((s.get('spent') or {}).get('ranges') or {}).get(selected) or {}
        return selected=='all' or figure.get('requests',0)>0 or start<=s.get('at',0)<=end
    if found is not None:found=[s for s in found if active_then(s)]
    label=RANGES[selected] if selected!='all' else '近 30 天'
    if found is None:badge='读取失败' if refresh_failed(error) else '待同步'
    else:
        running=sum(s['state']=='running' for s in found);idle=len(found)-running
        badge=' · '.join(part for part in (('%d 运行中'%running) if running else '',('%d 空闲'%idle) if idle else '') if part) or '没有会话'
    lines=[item('会话',badge=badge,sfimage='terminal')]
    unit=currency_unit(data) or {'symbol':'$','rate':1}
    def priced(figure):
        """A cost as the cards write it: 已知 when some requests are unpriced, 费用待定价 when all are."""
        figure=figure or {}
        if not figure.get('requests'):return unit['symbol']+'%.2f'%0.0
        if figure['requests']>figure.get('unpriced',0):return ('已知 ' if figure.get('unpriced') else '')+unit['symbol']+'%.2f'%(figure['cost']*unit['rate'])
        return '费用待定价'
    # Sessions of one name (untitled ones go by their project folder, and a program's runs have no title) are told
    # apart by when each began: the time today, the date as well before.
    names=[session_name(s) for s in found or []]
    today=datetime.fromtimestamp(time.time()).strftime('%Y-%m-%d')
    for s,name in zip(found or [],names):
        began=s.get('started')
        if isinstance(began,(int,float)) and names.count(name)>1:
            moment=datetime.fromtimestamp(began)
            name='%s · %s'%(name,moment.strftime('%H:%M' if moment.strftime('%Y-%m-%d')==today else '%m-%d %H:%M'))
        ago=max(0,int(time.time()-s['at']))
        # The model already says whose it is, so "Claude" goes; the line stays short enough not to wrap.
        model=model_title(model_key(s['model'])).removeprefix('Claude ') if s.get('model') else ''
        running=s['state']=='running'
        turns=s.get('turns') or []
        # A session is running or it is not: running for as long as this turn has, idle since it last changed.
        latest=next((t for t in turns if t['requests']),None)
        # 12 分钟; 3 小时 from an hour on (a session stays listed a day).
        def lasted(seconds):return '%d 分钟'%(seconds//60) if seconds<3600 else '%d 小时'%(seconds//3600)
        if running:
            started=(turns[0].get('at') if turns else None) or (latest.get('at') if latest else None)
            seconds=int(max(0,time.time()-started)) if isinstance(started,(int,float)) else 0
            state='运行中 '+lasted(seconds) if seconds>=60 else '运行中'
        else:state='空闲' if ago<60 else '空闲 '+lasted(ago)
        # A session whose record keeps no requests (the Gemini app's) counts the user's messages instead.
        rounds=s.get('rounds')
        rounds='%d 轮'%rounds if isinstance(rounds,int) and not isinstance(rounds,bool) and rounds>0 else ''
        detail=' · '.join(part for part in (state,model,s.get('effort') or '',rounds) if part)
        # The live figure: what the session cost in the range the panel shows, as the other tabs count, rising as it
        # works; 全部 (or a reading from before ranges were kept) the whole session. This turn's tokens until the cost
        # is read. The whole session's cost heads its turns.
        spent=s.get('spent') or {};ranges=spent.get('ranges')
        total='累计 '+priced(spent) if spent.get('requests',0)>spent.get('unpriced',0) else None
        if spent.get('requests'):live=priced(ranges.get(selected) if isinstance(ranges,dict) and selected!='all' else spent)
        else:live=fmt_tokens(latest['tokens'])+' Token' if latest else ('运行中' if running else '空闲')
        # Two sessions can share a name: the panel tells them apart by panelkey.
        module='claude' if s['tool']=='Claude' else 'codex' if s['tool']=='ChatGPT' else s.get('module')
        lines.append(item(name,level=1,badge=live,paneldetail=detail,panelstatus='new' if running else 'unknown',panelkey=s.get('id'),
                          paneltool=module,paneleffort=claude_records.reasoning_effort(s.get("effort")),**session_icon(s['tool'],s.get('module'))))
        lines.extend(turn_lines(turns,unit,s.get('project') if s.get('title') else None,total))
    if found is not None and not found:lines.append(item(label+'没有会话',level=1,color=MUTED,size=11))
    # Which sessions are listed and what their figures count.
    elif found:
        counted='金额只算'+label if selected!='all' else '金额为会话累计'
        lines.append(item(label+'活动过的会话 · '+counted,level=1,color=MUTED,size=11))
    lines.append('-----')
    alerts_on=view_settings()['sessionAlerts']
    lines.append(item('这一轮完成时提醒',level=1,sfimage='bell',checked=alerts_on,paneldetail='运行中的会话这一轮完成时发通知',
                      **act('set-session-alerts','false' if alerts_on else 'true')))
    return lines


def session_icon(tool,module):
    """A session's logo: its tool's (Claude's, ChatGPT's), else its module's, else a terminal."""
    if tool=='Claude':return brand_icon('claude-subscription')
    if tool=='ChatGPT':return brand_icon('chatgpt')
    if module=='deepseek-harness':return brand_icon('deepseek')
    if module in MODULE_LOGOS:
        name,template=MODULE_LOGOS[module]
        raw=memoized(('logo',name),lambda:read_logo(os.path.join(LOGO_DIR,name)))
        if raw:return {('templateimage' if template else 'image'):raw,'width':MENU_ICON_SIZE,'height':MENU_ICON_SIZE}
    return {'sfimage':'terminal'}


def komari_lines(data):
    if not KOMARI_BASE_URL:
        return [item("Komari 监控",badge="未配置",sfimage="server.rack"),
                item("设置面板地址…",level=1,**act("configure-connection","komari"))]
    payload = data.get("komari") or {}
    servers = payload.get("servers") or []
    error = data.get("komari_error")
    fetched = payload.get("_fetchedAt")
    age = max(0, time.time() - fetched) if isinstance(fetched, (int, float)) and fetched > 0 else float("inf")
    live = bool(payload.get("statusAvailable")) and age <= 90 and not error
    online = sum(row.get("online") is True for row in servers)
    unknown = sum(not isinstance(row.get("online"), bool) for row in servers)
    if not servers:
        summary = "连接失败" if refresh_failed(error) else "暂无服务器" if payload else "待同步"
    elif not live:
        summary = "状态待更新"
    elif unknown:
        summary = "%d 在线 · %d 未知" % (online, unknown)
    else:
        summary = "%d/%d 在线" % (online, len(servers))
    # A parent opens only its submenu. The dashboard link is a separate child action.
    # Like every other homepage row, the status sits on the right rather than in the name.
    lines = [item("Komari 监控", badge=summary, sfimage="server.rack", color=None,
                  tooltip="Komari · " + summary + " · " + freshness(payload))]
    for row in sorted(servers, key=lambda value: (-float(value.get("weight") or 0), str(value.get("name") or ""))):
        state = row.get("online") if live else None
        mark, label = ("●", "在线") if state is True else (("○", "离线") if state is False else ("?", "待更新"))
        name = shorten(row.get("name") or row.get("uuid"), 18)
        expiry, days = komari_expiry(row)
        cpu, ram = "—", "—"
        if state is True:
            try:
                cpu = "%.0f%%" % float(row.get("cpu") or 0)
                total = float(row.get("ram_total") or 0)
                if total > 0: ram = "%.0f%%" % (float(row.get("ram") or 0) * 100 / total)
            except (TypeError, ValueError):
                pass
        detail = "%s · CPU %s · 内存 %s · 到期 %s" % (label, cpu, ram, expiry)
        expiry_text = expiry
        if days is not None and days <= 7:
            expiry_text += " 已到期" if days < 0 else (" 今天到期" if days == 0 else " · %d天后" % days)
        color = KOMARI_ONLINE if state is True else BAD if state is False else MUTED
        url = KOMARI_BASE_URL + "/instance/" + urllib.parse.quote(str(row.get("uuid") or ""), safe="")
        lines.append(item("%s %s  %s · %s" % (mark, pad_display(name, 18), label, expiry_text),
                          level=1, color=color, font="Menlo", size=12, tooltip=detail, href=url,
                          panelstatus="ok" if state is True else "issue" if state is False else "unknown"))
    lines.extend(["-----", refresh_row('komari',payload,error), item("打开 Komari 面板", level=1, href=KOMARI_BASE_URL)])
    return lines


def unfiltered_management_lines(data):
    """Group operations by the application they actually control."""
    accounts=(data.get('accounts') or {}).get('accounts') or []
    healthy=bool(data.get('healthz')) and not refresh_failed(data.get('healthz_error'));pending=opencodex_pending(data)
    readiness=(ready_state(data) or {}).get('status')
    status=(('启动失败' if readiness=='failed' else '正在启动' if readiness in ('pending','starting') else '')
            if healthy else ('待同步' if pending else '未连接'))
    lines=resource_lines(data)+[item('OpenCodex 管理'+(' · '+status if status else ''),sfimage='slider.horizontal.3')]
    children=[]
    children.extend([item('打开控制台',href=BASE+'/',sfimage='macwindow'),
                     item('查看完整用量',href=NATIVE_USAGE_URL,sfimage='chart.bar.xaxis')])
    if healthy:
        children.extend(['---',item('ChatGPT 账户 · %d'%len(accounts),panelsection=True,color=MUTED,size=11)])
        children.extend(account_quick_lines(data))
        children.extend(['---',item('同步模型到 ChatGPT',sfimage='arrow.triangle.2.circlepath',**act('sync')),
                         item('检查更新',sfimage='arrow.down.circle',**act('check-update')),
                         item('打开代理日志',sfimage='doc.text',**act('logs')),
                         item('重新启动代理…',sfimage='arrow.clockwise',**act('restart')),
                         item('停止代理…',sfimage='stop.circle',color=BAD,**act('stop'))])
    elif not pending:
        children.extend(['---',item('启动 OpenCodex 代理',sfimage='play.fill',**act('start')),
                         item('修复自启动服务',sfimage='wrench.and.screwdriver',**act('repair')),
                         item('查看 ocx status',sfimage='terminal',**act('status'))])
    if healthy:
        children.extend(['---',item('数据更新时间',panelsection=True,color=MUTED,size=11)])
        # The homepage reads the selected range bundle; OpenCodex's part of it carries when it was last read.
        usage=data.get('range_usage') or {}
        ocx_usage=usage.get('opencodex') or {}
        ocx_read={'_fetchedAt':ocx_usage.get('readAt') or (usage.get('_fetchedAt') if ocx_usage.get('summary') else None)}
        for label,payload,error in [('用量统计 · '+RANGES.get(usage.get('range') or selected_range(),''),ocx_read,data.get('range_usage_error') or ocx_usage.get('refreshError') or ocx_usage.get('error')),
                                    ('供应商余额',data.get('provider_quotas') or {},data.get('provider_quotas_error'))]:
            status=freshness(payload)
            if error and (not isinstance(error,(list,tuple)) or refresh_failed(error)):
                status=status+' · 本次读取失败' if payload.get('_fetchedAt') else '读取失败'
            children.append(item(label,badge=status,color=MUTED,size=11))
    lines.extend(nest(children))
    if module_enabled('sessions'):lines.extend(sessions_lines(data))
    lines.extend(komari_lines(data));lines.extend(app_update_lines(data));lines.extend(self_update_lines(data));lines.append('---')
    lines.append(item('刷新数据',sfimage='arrow.clockwise',**act('refresh')))
    return lines


def management_lines(data):
    rows=unfiltered_management_lines(data);result=[];keep=True
    for row in rows:
        if row=='---':
            if result and result[-1]!='---':result.append(row)
            continue
        if not row.startswith('--'):
            key=next((key for prefix,key in [('OpenCodex 管理','opencodex'),('Komari 监控','komari'),('工具更新','updates')] if row.startswith(prefix)),None)
            keep=key is None or module_enabled(key)
        if keep:result.append(row)
    while result and result[-1]=='---':result.pop()
    return result


def chatgpt_window_label(w):
    minutes=w.get('minutes') or 0
    span='本周' if minutes==10080 else ('%g 小时'%(minutes/60)) if minutes>=60 else ('%g 分钟'%minutes)
    # The plan's own limit goes by its span alone (the page is already ChatGPT 订阅); another limit keeps its name.
    return span if str(w['name']).lower() in ('codex','chatgpt') else str(w['name'])+' · '+span


def chatgpt_lines(data):
    label=catalog.BY_KEY['chatgpt'].label
    if chatgpt_source()=='proxy':
        usage=account_usage(data);known=[used for _,used,_ in usage if used is not None]
        error=proxy_quota_error(data);failed=refresh_failed(error)
        if not usage:badge='待同步' if ocx_configured() else '未配置'
        elif len(usage)==1:badge=(used_text(usage[0][1]) if usage[0][1] is not None else '额度待同步')+usage[0][2]
        else:badge='已用 '+' · '.join('%s %s%s'%(name,'%g%%'%round(used,1) if used is not None else '—',state) for name,used,state in usage)
        compact='%d 个账户'%len(usage)
        if len(usage)>2 or len(badge)>32:badge=compact
        lines=[item(label,badge=with_failure(badge,bool(usage),failed),
            panelfallback=with_failure(compact,True,failed) if len(usage)>1 and badge!=compact else None,
            **brand_icon('chatgpt'),panelusagelevel=usage_level(max(known),failed) if known else None)]
        lines.append(item('来源 · OpenCodex 账户 · 编程工具额度',level=1,color=MUTED,size=10))
        for name,used,state in usage:
            lines.append(item(name,level=1,badge=(used_text(used) if used is not None else '额度待同步')+state,
                              panelusagelevel=usage_level(used,failed) if used is not None else None))
        if ocx_configured():lines.append(refresh_row('chatgpt',data.get('quota') or {},error))
        lines.append(item('打开账户管理',level=1,href=BASE+'/',sfimage='arrow.up.right'))
        return lines
    payload=data.get('chatgpt') or {};windows=[w for w in payload.get('windows') or [] if known_share(w)];error=data.get('chatgpt_error');failed=refresh_failed(error)
    visible=[w for w in windows if not w.get('resetsAt') or w['resetsAt']>time.time()]
    most=max((100-w['remaining'] for w in visible),default=None)
    # 本周已用: the week's own window; with none, the tightest.
    week=next((100-w['remaining'] for w in visible if chatgpt_window_label(w)=='本周'),None)
    headline=headline_used(week,most)
    badge=headline[1] if headline else ('未配置' if not chatgpt_configured() else payload.get('state','待同步'))
    if windows and not visible:badge='待刷新'
    # 订阅额度框架: the windows used up (or ordinary use stopped) with Credits left, the Credits go beside the week's
    # share, in orange; the free resets are on its page.
    credits=payload.get('credits') if isinstance(payload.get('credits'),dict) else None
    unlimited=bool(credits) and credits.get('unlimited') is True
    balance=credits_amount(credits.get('balance') or 0) if credits else None
    exhausted=(most is not None and most>=100) or bool(payload.get('blocked'))
    # Only with Credits left: unlimited, or a balance that displays above 0; none (0, dust, or null), red 已用 100%
    # (R9-3, R10-13).
    figure=credits.get('balance') if credits else None
    left=unlimited or (isinstance(figure,(int,float)) and not isinstance(figure,bool) and figure>=0.05)
    on_reserve=exhausted and credits is not None and left and bool(visible)
    if on_reserve:badge='Credits 不限' if unlimited else '余 %s Credits'%balance
    resets=payload.get('resets') if isinstance(payload.get('resets'),dict) else {}
    offered=resets.get('count') or 0
    limits=[(chatgpt_window_label(w),100-w['remaining'],chatgpt_window_label(w)=='5 小时') for w in visible]
    lines=[item(label,badge=with_failure(badge,bool(visible),failed),panelgauges=gauges(plan_bars(limits),failed),paneldetail=reserve_week(on_reserve,limits),**brand_icon('chatgpt'),
                panelusagelevel=(reserve_level(failed) if on_reserve else usage_level(headline[0] if headline else None,failed)) if visible else None,panelshare=reserve_share(on_reserve,most),panelsharelevel=reserve_share_level(on_reserve,most,failed))]
    lines.append(item('来源 · 本机登录 · 编程工具额度',level=1,color=MUTED,size=10))
    for w in visible:
        minutes=w.get('minutes') or 0
        lines.append(item(chatgpt_window_label(w),level=1,badge=used_text(100-w['remaining']),panelusagelevel=usage_level(100-w['remaining'],failed),
                          paneldetail=window_detail(100-w['remaining'],w.get('resetsAt'),minutes*60,payload.get('_fetchedAt'),failed)))
    if not visible and not failed and payload.get('state'):lines.append(item(payload['state'],level=1,color=MUTED,size=10))
    # What is left once the windows are used up, and the free resets: after the windows, as on every plan.
    if credits is not None:lines.append(item('Credits',level=1,badge='不限' if unlimited else '余 '+balance,paneldetail='窗口用完后按用量扣除'))
    if offered:
        expires=resets.get('expiresAt')
        detail='最早 %s 过期 · 在 Codex 里使用'%datetime.fromtimestamp(expires,local_zone()).strftime('%m/%d') if expires else '一次补满窗口 · 在 Codex 里使用'
        lines.append(item('免费重置',level=1,badge='可用 %d 次'%offered,paneldetail=detail))
    if chatgpt_configured():lines.append(refresh_row('chatgpt',payload,error))
    lines.append(item('打开 ChatGPT',level=1,href='https://chatgpt.com',sfimage='arrow.up.right'))
    return lines


def detected_modules():
    return discovery.detect({key:source_path(key) for key in preferences.USAGE},HOME,ocx_configured(),KOMARI_BASE_URL,app_roots=app_roots(),chatgpt_home=chatgpt_home(),configured_subscriptions=view_settings()['configuredSubscriptions'])


def detection_help_entries():
    return [
        {'label':'把新找到的加到主页，已勾选的不变；不读取对话正文，不显示 Key','children':[]},
        {'label':'','separator':True,'children':[]},
        {'label':'开始检测…','symbol':'sparkle.magnifyingglass','action':['detect-modules'],'children':[]},
    ]


# SwiftBar greys out right-click rows that have neither an action nor a submenu, so every row here does something.
def about_menu_lines():
    """SwiftBar's own About popover has a fixed size; this submenu shows the same facts compactly."""
    return [item('关于 Starmeter',**logo_mark(MENU_ICON_SIZE)),
            item('版本 '+VERSION+' · 更新记录',level=1,sfimage='tag',href=REPOSITORY+'/blob/main/CHANGELOG.md'),
            item('作者 '+AUTHOR+' · GitHub 仓库',level=1,sfimage='person.crop.circle',href=REPOSITORY)]


def detection_menu_lines():
    # One clickable row: its confirmation dialog explains what detection reads and what it replaces.
    return [item('自动检测…',sfimage='sparkle.magnifyingglass',**act('detect-modules'))]


def source_locations(key):
    """The actual collector roots, not merely the application installation path."""
    root=source_path(key)
    if key=='claude':return [root]+[str(p) for p in claude_desktop.project_roots(HOME)]
    if key=='workbuddy':
        roots=[os.path.join(root,n,'projects') for n in ('.workbuddy-ai','.workbuddy') if os.path.isdir(os.path.join(root,n,'projects'))]
        if roots:return roots
        if root==HOME:return [os.path.join(HOME,'.workbuddy-ai','projects')]
        if os.path.isdir(os.path.join(root,'projects')):return [os.path.join(root,'projects')]
    if key=='codex':
        roots=[os.path.join(root,n) for n in ('sessions','archived_sessions') if os.path.isdir(os.path.join(root,n))]
        if roots:return roots
    # Gemini CLI's sessions and the folders Antigravity's app, agy CLI and IDE keep their conversations in.
    if key=='gemini':
        folders=[os.path.join(root,n) for n in ('tmp','antigravity/conversations','antigravity-cli/conversations','antigravity-ide/conversations') if os.path.isdir(os.path.join(root,n))]
        if folders:return folders
    if key=='qoder' and os.path.isdir(os.path.join(root,'projects')):return [os.path.join(root,'projects')]
    return [os.path.abspath(root)] if root else []


def location_entry(label,paths):
    # A path or address the panel shows exactly as written, never converted to 繁體中文 or English.
    return {'label':label,'detail':'\n'.join(paths),'verbatim':True,'children':[]}


def client_connection_entry(key):
    proxy=key=='opencodex';configured=ocx_configured() if proxy else connection_ready('chatgpt')
    root=OCX_HOME if proxy else chatgpt_home()
    children=[]
    if not proxy:
        children.append({'label':'当前来源 · '+('OpenCodex 账户' if chatgpt_source()=='proxy' else '本机 ChatGPT 登录'),'children':[]})
        children.append({'label':'勾选 OpenCodex 后改用 OpenCodex 账户','children':[]})
        if chatgpt_source()=='proxy':children.append(location_entry('账户管理地址',[BASE]))
        children.append({'label':'','separator':True,'children':[]})
    children.append(location_entry('配置目录' if proxy else '本机登录目录',[root]))
    if proxy:
        children.extend([location_entry('管理地址',[BASE]),location_entry('管理令牌文件',[TOKEN_FILE])])
    children.append({'label':'选择配置目录…','symbol':'folder','action':['choose-client-home',key],'children':[]})
    if proxy:children.extend([
        {'label':'修改管理地址…','action':['set-proxy-address'],'children':[]},
        {'label':'选择管理令牌文件…','action':['choose-admin-token'],'children':[]}])
    children.append({'label':'恢复自动读取','action':['reset-client-connection',key],'children':[]})
    if not proxy:
        children.append({'label':'账号别名…','symbol':'tag','action':['set-account-alias','chatgpt'],'children':[]})
        if chatgpt_source() != 'proxy':
            children.append({'label':'添加账号目录…','symbol':'plus','action':['add-account-dir','chatgpt'],'children':[]})
    if os.path.isdir(root):children.append({'label':'在资源管理器中打开' if DESKTOP is not None else '在 Finder 中打开','symbol':'folder','action':['reveal-client-home',key],'children':[]})
    return {'label':'OpenCodex' if proxy else 'ChatGPT 订阅','value':'已配置' if configured else '未配置','symbol':'network' if proxy else 'person.crop.circle','children':children}


def detection_cache_name():
    """The cache of what detection last found here, for these folders: the modules' pages say from it whether each
    tool was found, for five minutes, or until 重新查找 or 开始检测 looks again."""
    return 'configured-sources-'+hashlib.sha256(json.dumps([(k,source_path(k)) for k in preferences.USAGE]).encode()).hexdigest()[:12]


LOOKED_FOR = 600  # How long the answer to 重新查找 shows on its row: long enough to read on coming back to the page.


def look_again(key, check):
    """重新查找 on a tool's page, telling right there what the last look found: on the homepage now (green), or what to
    do next (orange)."""
    row={'label':'重新查找','action':['detect-source',key],'children':[]}
    if check and check.get('found'):row.update(statusLight='ok',detail='刚才找到了，已加到主页' if check.get('added') else '刚才找到了，已在主页上')
    elif check:row.update(statusLight='issue',detail='刚才没找到：装好、用过一次后再查，或选记录目录')
    else:row['symbol']='sparkle.magnifyingglass'
    return row


def module_connections(data=None):
    detected,_=cached_fetch(detection_cache_name(),lambda:({'modules':detected_modules()},None),300)
    found=set((detected or {}).get('modules',[]));connections={}
    checks=read_cache('source-checks');now=time.time()
    for key,label,_ in preferences.MODULES:
        if key=='cursor':connections[key]=cursor_connection_entry(key in found);continue
        if key in preferences.USAGE and key!='opencodex':
            custom=bool(view_settings()['paths'].get('claude-app' if key=='claude' else key))
            configured=key in found or bool(custom and os.path.exists(source_path(key)))
            if key=='deepseek-harness':configured=os.path.isdir(source_path(key))
            # 重新查找 looks for this tool again at once and puts it on the homepage when found; going back to finding
            # it automatically only means something once a folder was chosen.
            children=[{'label':('来源 · 自定记录目录' if custom else '来源 · 自动读取本机客户端') if configured else '未发现客户端或用量记录','children':[]},
                      look_again(key,checks.get(key) if isinstance(checks.get(key),dict) and now-float(checks[key].get('checkedAt') or 0)<LOOKED_FOR else None),
                      {'label':'选择记录目录…','action':['choose-source',key],'children':[]}]
            if custom:children.append({'label':'恢复自动查找','action':['auto-source',key],'children':[]})
            if configured:
                locations=source_locations(key)
                if locations:children.insert(1,location_entry('读取目录' if any(os.path.exists(p) for p in locations) else '默认目录 · 尚未生成',locations))
                if any(os.path.exists(p) for p in locations):children.insert(2,{'label':'在资源管理器中打开' if DESKTOP is not None else '在 Finder 中打开','symbol':'folder','action':['reveal-source',key],'children':[]})
            connections[key]={'label':label,'value':'已配置' if configured else '未配置','symbol':'folder','children':children}
            if key=='magpie':
                children[0]['label']='来源 · Magpie 本机网关记录' if configured else '未发现 Magpie 或网关记录'
                if configured:
                    children.insert(1,{'label':'只读取 usage.jsonl','children':[]})
                app=update_app_path(key)
                if app:children.append({'label':'打开 Magpie','symbol':'macwindow','href':'file://'+urllib.parse.quote(app),'children':[]})
            if key=='codex':
                children[0]['label']='来源 · 编程客户端的本机记录'
                children.insert(1,{'label':'仅编程会话，不含普通聊天','children':[]})
            if key=='gemini' and not custom:
                children[0]['label']='来源 · Gemini CLI 与 Antigravity' if configured else '未发现 Gemini CLI 或 Antigravity 的记录'
                if configured:children.insert(1,{'label':'含 Antigravity 的 App、agy CLI 与 IDE','children':[]})
            if key=='claude':
                children[0]['label']='来源 · Claude 桌面 App 与 Claude Code'
                children.insert(1,{'label':'含 VS Code、JetBrains 与终端里的会话','children':[]})
                for child in children:
                    if child.get('action')==['choose-source','claude']:child['label']='选择 Claude 数据目录…'
                children.append({'label':'打开 Claude','symbol':'macwindow','action':['open-claude'],'children':[]})
    for service in catalog.SERVICES:
        if service.key=='chatgpt':row=client_connection_entry('chatgpt')
        elif service.key=='cursor-subscription':
            base=cursor_connection_entry(True)
            row=dict(base,label=service.label,children=list(base['children'])+[{'label':'账号别名…','symbol':'tag','action':['set-account-alias','cursor-subscription'],'children':[]}])
        else:row=service_connection_entry(service.key,data)
        connections[service.key]=row
    connections['opencodex']=client_connection_entry('opencodex')
    connections['komari']=service_connection_entry('komari')
    return connections


def cursor_connection_entry(installed):
    enabled=view_settings()['cursorUsage']
    # Cursor became Grok Build on 2026-11-30: said first while people still know it by the old name.
    children=[{'label':'原名 Cursor，2026 年 11 月 30 日改名','children':[]},
              {'label':'读取 Grok Build 用量记录','detail':'用本机 Grok Build 登录查询 cursor.com，令牌只在内存中使用','checked':enabled,
               'action':['set-cursor-usage','false' if enabled else 'true'],'children':[]},
              {'label':'来源 · Grok Build 桌面版与 Cursor CLI','children':[]},
              {'label':'两者同一账户，用量都在账户记录里','children':[]},
              location_entry('登录来源',[os.path.join(source_path('cursor'),'state.vscdb'),str(cursor.cli_auth(HOME))])]
    # The keychain switch the Cursor page has, here too.
    keychain=view_settings()['cursorKeychain']
    if enabled and sys.platform=='darwin' and (keychain or cursor.login_encrypted(HOME)):
        children.insert(2,{'label':'从钥匙串读取登录','detail':('用钥匙串里的“Cursor Safe Storage”解开 Grok Build 的登录，令牌只在内存中使用' if keychain
                           else '这个版本的 Grok Build 把登录加密存进了钥匙串；打开后 macOS 会询问是否允许，选“始终允许”'),
                           'symbol':'lock','checked':keychain,'action':['set-cursor-keychain','false' if keychain else 'true'],'children':[]})
    app=update_app_path('cursor')
    if app:children.append({'label':'打开 Grok Build','symbol':'macwindow','href':'file://'+urllib.parse.quote(app),'children':[]})
    return {'label':'Grok Build','value':'已配置' if enabled else '未配置','symbol':'key','children':children}


def service_connection_entry(key,data=None):
    service=catalog.BY_KEY.get(key);configured=connection_ready(key)
    if service and service.category=='API':
        # Same key list as the homepage, plus pointing the classic connection at a key file.
        children=panel_entries(api_lines(key,data or {}))[0]['children']
        # Off the homepage nothing reads it in the background, so 立即刷新 would have nothing to do here.
        if not module_enabled(key):
            def without_refresh(rows):
                return [dict(row,children=without_refresh(row.get('children') or [])) for row in rows if (row.get('action') or [None])[0]!='refresh-now']
            children=without_refresh(children)
        children.insert(len(children)-1,{'label':'选择密钥文件…','action':['configure-connection',key],'children':[]})
        if not configured and key in catalog.SETUP_NOTES:children.insert(0,{'label':catalog.SETUP_NOTES[key],'children':[]})
        return {'label':service.label,'value':'已配置' if configured else '未配置','symbol':'key','children':children}
    if key=='claude-subscription':
        if DESKTOP is not None:
            return {'label':service.label,'value':'已配置' if configured else '未配置','symbol':'person.crop.circle','children':[
                {'label':'Claude Code 登录查询','checked':view_settings()['claudeOAuthUsage'],
                 'action':['set-claude-oauth','false' if view_settings()['claudeOAuthUsage'] else 'true'],'children':[]},
                location_entry('Code 登录目录',[str(claude_oauth.config_root())]),
                location_entry('App 快照文件',[os.path.join(source_path('claude'),'plan-usage-history.json')]),
                {'label':'选择 Claude 数据目录…','action':['choose-source','claude'],'children':[]},
                {'label':'打开订阅用量','href':service.url,'children':[]}]}
        return {'label':service.label,'value':'已配置' if configured else '未配置','symbol':'person.crop.circle','children':[
            {'label':'Claude Code 登录查询','checked':view_settings()['claudeOAuthUsage'],'action':['set-claude-oauth','false' if view_settings()['claudeOAuthUsage'] else 'true'],'children':[]},
            location_entry('Code 登录来源',[str(claude_oauth.config_root())]),
            {'label':'关闭本机回传' if claude_local.enabled(STATE_DIR) else '启用本机用量回传…','action':['set-claude-local','false' if claude_local.enabled(STATE_DIR) else 'true'],'children':[]},
            location_entry('本机快照',[os.path.join(STATE_DIR,claude_local.SNAPSHOT)]) if claude_local.enabled(STATE_DIR) else location_entry('App 快照文件',[os.path.join(source_path('claude'),'plan-usage-history.json')]),
            *([{'label':'清除在线查询授权','action':['set-claude-live','false'],'children':[]}] if view_settings()['claudeLiveUsage'] else []),
            {'label':'选择 Claude 数据目录…','action':['choose-source','claude'],'children':[]},
            {'label':'账号别名…','symbol':'tag','action':['set-account-alias','claude-subscription'],'children':[]},
            {'label':'添加账号目录…','symbol':'plus','action':['add-account-dir','claude-subscription'],'children':[]},
            {'label':'打开 Claude','action':['open-claude'],'children':[]},
            {'label':'打开订阅用量','href':service.url,'children':[]}]}
    if key in catalog.MANUAL_SUBSCRIPTIONS:
        children=[{'label':'手动标记，未验证套餐','children':[]}]
        if configured:children.append(location_entry('本机标记文件',[os.path.join(STATE_DIR,'preferences.json')]))
        children.extend([{'label':'清除配置标记' if configured else '标记为已配置','action':['set-subscription',key,'false' if configured else 'true'],'children':[]},
                         {'label':'打开订阅管理','symbol':'arrow.up.right','href':service.url,'children':[]}])
    elif key=='minimax':
        children=[location_entry('密钥文件',[os.path.abspath(os.path.expanduser(os.environ['MINIMAX_API_KEY_FILE']))])] if configured and os.environ.get('MINIMAX_API_KEY_FILE') else []
        if not configured and key in catalog.SETUP_NOTES:children.append({'label':catalog.SETUP_NOTES[key],'children':[]})
        children.append({'label':'选择密钥文件…','action':['configure-connection',key],'children':[]})
        children.append({'label':'添加 Key…','symbol':'plus','action':['add-api-key','minimax'],'children':[]})
        if configured:children.append({'label':'清除连接设置…','action':['clear-connection',key],'children':[]})
        children.append({'label':'打开用量与账单','symbol':'arrow.up.right','href':service.url,'children':[]})
    elif key=='gemini-subscription':
        # Asked of Antigravity's app on this computer, nothing to set up: where it comes from and when it updates.
        children=[{'label':'来源 · Antigravity 本机额度','children':[]},{'label':'Antigravity 开着时每分钟更新；关着时保留最近一次读到的额度','children':[]},
                  {'label':'账号别名…','symbol':'tag','action':['set-account-alias','gemini-subscription'],'children':[]}]
        app=antigravity_app()
        if app:children.append({'label':'打开 Antigravity','symbol':'macwindow','href':'file://'+urllib.parse.quote(app),'children':[]})
        children.append({'label':'打开订阅管理','symbol':'arrow.up.right','href':service.url,'children':[]})
    elif key=='qoder-subscription':
        # Read from the Qoder CN app's own log, nothing to set up: where it reads, and how to bring it up to date.
        roots=[str(root) for root in qoder.log_roots(HOME)];found=[root for root in roots if os.path.isdir(root)]
        children=[{'label':'来源 · Qoder 桌面 App 的本机日志','children':[]},
                  {'label':'在 Qoder 窗口右下角打开 Credits 用量后更新','children':[]},
                  location_entry('日志目录',found or roots[:1]),
                  {'label':'账号别名…','symbol':'tag','action':['set-account-alias','qoder-subscription'],'children':[]}]
        app=update_app_path('qoder')
        if app:children.append({'label':'打开 Qoder','symbol':'macwindow','href':'file://'+urllib.parse.quote(app),'children':[]})
        children.append({'label':'打开订阅用量','symbol':'arrow.up.right','href':service.url,'children':[]})
    else:
        children=[location_entry('面板地址',[KOMARI_BASE_URL])] if configured else []
        children.append({'label':'设置面板地址…','action':['configure-connection',key],'children':[]})
        if configured:children.append({'label':'清除连接设置…','action':['clear-connection',key],'children':[]})
    return {'label':service.label if service else 'Komari 监控','value':'已配置' if configured else '未配置',
            'symbol':'server.rack' if key=='komari' else 'person.crop.circle' if service.category=='订阅' else 'key','children':children}


def apply_client_connection(values,module=None):
    """Only the plugin's overrides change; client files and global environment stay intact."""
    global OCX_HOME,TOKEN_FILE,CONFIG_FILE,SERVICE_LOG,BASE,NATIVE_USAGE_URL
    save_overrides(values)
    OCX_HOME=os.path.expanduser(os.environ.get('OCX_HOME') or os.path.join(HOME,'.opencodex'))
    TOKEN_FILE=os.path.expanduser(os.environ.get('OCX_TOKEN_FILE') or os.path.join(OCX_HOME,'admin-api-token'))
    CONFIG_FILE=os.path.join(OCX_HOME,'config.json');SERVICE_LOG=os.path.join(OCX_HOME,'service.log')
    BASE=detect_base();NATIVE_USAGE_URL=BASE+'/#usage'
    if module:preferences.update(STATE_DIR,'module',module,'true')
    sync_connection_cache();schedule_background_refresh()


def configure_client_action(name,extra):
    key=extra[0] if len(extra)==1 else ''
    if name in ('choose-client-home','reset-client-connection','reveal-client-home') and key not in ('chatgpt','opencodex'):raise ValueError('invalid client')
    if name=='reveal-client-home':
        root=OCX_HOME if key=='opencodex' else chatgpt_home()
        if os.path.isdir(root):open_local(root)
        return
    if name=='reset-client-connection':
        values={'OCX_CHATGPT_HOME':''} if key=='chatgpt' else {'OCX_HOME':'','OCX_BASE_URL':'','OCX_TOKEN_FILE':''}
    elif name=='choose-client-home':
        message='选择包含 auth.json 的 ChatGPT 编程客户端配置目录' if key=='chatgpt' else '选择 OpenCodex 配置目录；自动读取其中的运行端口和管理令牌'
        chosen=choose_local_path(message,folder=True)
        if not chosen:return
        root=os.path.abspath(os.path.expanduser(chosen))
        if not os.path.isdir(root):return
        if key=='chatgpt':
            auth=discovery.read_object(os.path.join(root,'auth.json'));tokens=auth.get('tokens') if isinstance(auth.get('tokens'),dict) else {}
            if auth.get('auth_mode') not in ('chatgpt','chatgptAuthTokens') and not tokens.get('access_token'):
                dialog_error('未找到 ChatGPT 登录','请选择已通过 ChatGPT 账户登录的 ChatGPT 编程客户端配置目录。仅 API Key 登录不能读取订阅额度。');return
            values={'OCX_CHATGPT_HOME':root}
        else:
            if not any(os.path.isfile(os.path.join(root,n)) for n in ('runtime-port.json','admin-api-token','config.json')):
                dialog_error('未找到 OpenCodex 配置','请选择包含运行端口、管理令牌或 config.json 的目录。');return
            values={'OCX_HOME':root,'OCX_BASE_URL':'','OCX_TOKEN_FILE':''}
    elif name=='set-proxy-address':
        if extra:raise ValueError('invalid proxy address action')
        chosen=text_dialog('OpenCodex 管理地址',BASE)
        if chosen is None:return
        url=connections.monitor_url(chosen)
        if not url:
            dialog_error('地址无效','请填写实际的 http:// 或 https:// 管理地址。');return
        values={'OCX_BASE_URL':url}
    elif name=='choose-admin-token':
        if extra:raise ValueError('invalid token action')
        chosen=choose_local_path('选择 OpenCodex 管理令牌文件；仅保存文件路径')
        if not chosen:return
        filename=os.path.abspath(os.path.expanduser(chosen))
        if not os.path.isfile(filename):return
        values={'OCX_TOKEN_FILE':filename}
    else:raise ValueError('invalid connection action')
    apply_client_connection(values,None if name=='reset-client-connection' else 'chatgpt' if key=='chatgpt' else 'opencodex')


def text_dialog(message,default='',hidden=False,title='连接设置'):
    if DESKTOP is not None:return DESKTOP.text_dialog(message,default,hidden,title)
    result=applescript('text returned of (display dialog '+as_expr(message)+' default answer '+as_literal(default)+(' with hidden answer' if hidden else '')
                       +' buttons {"取消", "保存"} default button "保存" cancel button "取消" with title '+as_literal(title)+')')
    return result.stdout.strip() if result.returncode==0 else None


def choose_region(title,prompt,first,second):
    """(first, second) are (label, value) pairs; the first one is preselected."""
    if DESKTOP is not None:return DESKTOP.choose_region(title,prompt,first,second)
    region=applescript('choose from list {'+as_literal(first[0])+', '+as_literal(second[0])+'} with title '+as_literal(title)+' with prompt '+as_literal(prompt)+' default items {'+as_literal(first[0])+'}')
    return {first[0]:first[1],second[0]:second[1]}.get(region.stdout.strip()) if region.returncode==0 else None


def ask_option(key,current=''):
    """Grok needs its Team ID, Kimi and MiniMax a region; None means the user cancelled."""
    if key=='grok':
        team=text_dialog('xAI Team ID（需要管理密钥，普通推理 API Key 不适用）',current)
        if team is not None and not re.fullmatch(r'[A-Za-z0-9_-]+',team):
            dialog_error('Team ID 无效','请填写 xAI 控制台中的 Team ID。');return None
        return team
    if key=='minimax':return choose_region('MiniMax 套餐','选择密钥所属地区',('国际站','international'),('中国站','china'))
    if key=='qoder-api':
        org=text_dialog('Qoder 组织 ID（组织设置网址 qoder.cn/organizations/<组织 ID>/settings 中的那一段）',current)
        if org is not None and not re.fullmatch(r'[A-Za-z0-9_-]+',org):
            dialog_error('组织 ID 无效','请填写 Qoder 组织设置网址中的组织 ID。');return None
        return org
    if key=='kimi-api':return choose_region('Kimi API','选择 Key 所属平台：中国站 platform.moonshot.cn，国际站 platform.moonshot.ai',('中国站','china'),('国际站','international'))
    return ''


def configure_connection(key,clear=False):
    global KOMARI_BASE_URL
    names={'komari':['KOMARI_BASE_URL'], 'deepseek':['DEEPSEEK_API_KEY','DEEPSEEK_API_KEY_FILE'],
           'grok':['XAI_MANAGEMENT_API_KEY','XAI_MANAGEMENT_API_KEY_FILE','XAI_TEAM_ID'],
           'minimax':['MINIMAX_API_KEY','MINIMAX_API_KEY_FILE','MINIMAX_REGION'],
           'kimi-api':['MOONSHOT_API_KEY','MOONSHOT_API_KEY_FILE','MOONSHOT_REGION'],
           'qoder-api':['QODER_CN_API_KEY','QODER_CN_API_KEY_FILE','QODER_CN_ORG_ID'],
           'claude-api':['ANTHROPIC_API_KEY','ANTHROPIC_API_KEY_FILE']}
    for api in catalog.PORTAL_APIS:
        names[api]=[name+suffix for name in catalog.credential_names(api) for suffix in ('','_FILE')]
    if key not in names:raise ValueError('invalid connection')
    values={name:'' for name in names[key]}
    if clear:
        if not confirm('清除连接设置？','清除插件保存的地址或密钥引用；插件保存的 Key 一并删除，你自己选择的密钥文件不会删除。',accept='清除设置'):return
    elif key=='komari':
        value=text_dialog('Komari 面板地址（http:// 或 https://）',KOMARI_BASE_URL)
        if value is None:return
        url=connections.monitor_url(value)
        if not url:
            dialog_error('地址无效','请填写实际面板地址，不使用示例地址、账号密码或查询参数。');return
        values['KOMARI_BASE_URL']=url
    else:
        filename=choose_local_path('选择 '+key+' 的密钥文本文件；只保存路径，不复制或展示密钥。')
        if not filename:return
        if not os.path.isfile(filename):return
        values[names[key][1]]=filename
        option=ask_option(key,os.environ.get({'grok':'XAI_TEAM_ID','qoder-api':'QODER_CN_ORG_ID'}.get(key,''),''))
        if option is None:return
        try:
            with open(filename,encoding='utf-8') as handle:chosen=handle.read().strip()
        except (OSError,ValueError):chosen=''
        if refuse_repeated(key,chosen,{'grok':{'team':option},'qoder-api':{'org':option}}.get(key,{}),named_keys(key)):return
        if option:values[names[key][2]]=option
    previous=[os.environ.get(name,'') for name in names[key] if name.endswith('_FILE')]
    save_overrides(values)
    for filename in previous:
        if filename and filename not in values.values() and connections.managed_key(STATE_DIR,filename):
            try:os.unlink(os.path.expanduser(filename))
            except OSError:pass
    KOMARI_BASE_URL=connections.monitor_url(os.environ.get('KOMARI_BASE_URL'))
    sync_connection_cache()
    if not clear:preferences.update(STATE_DIR,'module',key,'true')
    elif key!='deepseek' and not keystore.entries(STATE_DIR,key):preferences.update(STATE_DIR,'module',key,'false')
    # A newly saved key gets one check right away, so the row shows a result instead of nothing.
    if not clear and key in accounts.KEY_CHECKS:dispatch_key_check(key)
    schedule_background_refresh()


def add_api_key(provider):
    """A named key, typed once and kept in a private file; every prompt is answered before anything is written."""
    service=catalog.BY_KEY.get(provider)
    if not service or service.category!='API':raise ValueError('invalid API')
    name=text_dialog('给这把 Key 起个名字',('Key %d'%(len(api_keys(provider))+1)),title='添加 Key')
    if name is None:return
    if not keystore.LABEL.fullmatch(name):
        dialog_error('名字无效','请填写 1–24 个字符的名字。');return
    note='\n管理员 Key 权限很大，建议在控制台设置过期时间；插件只用它读取花费。' if provider=='claude-api' else ''
    secret=text_dialog({'grok':'xAI 管理密钥（Management API Key）','qoder-api':'Qoder 组织 API Key（组织管理员在 设置 → 高级 → API 密钥 创建，仅团队版/企业版）'}.get(provider,service.label+' Key')+'\n只保存在本机仅你可读的文件中，不会显示或上传。'+note,hidden=True,title='添加 Key')
    if secret is None:return
    if not connections.KEY_FORMAT.fullmatch(secret):
        dialog_error('Key 格式无效','请粘贴完整的 API Key，不含空格或换行。');return
    option=ask_option(provider)
    if option is None:return
    options={'grok':{'team':option},'kimi-api':{'region':option},'qoder-api':{'org':option}}.get(provider,{})
    if refuse_repeated(provider,secret,options):return
    key_id=keystore.add(STATE_DIR,provider,name,secret,options)
    preferences.update(STATE_DIR,'module',provider,'true')
    if provider in accounts.KEY_CHECKS:dispatch_key_check(provider,key_id)
    schedule_background_refresh()


def refuse_repeated(provider,secret,options,keys=None):
    """A key already here isn't added again: the same secret and, for Grok and Qoder CN, the same team or organization."""
    account=key_account(provider,{'id':'new','options':options})
    same=next((e for e in (api_keys(provider) if keys is None else keys)
               if secret and entry_secret(provider,e['id'])==secret and (account[0]=='key' or key_account(provider,e)==account)),None)
    if same:dialog_error('这把 Key 已经添加过','与「'+same['label']+'」是同一把 Key，不再重复添加。')
    return bool(same)


def rename_api_key(provider,key_id):
    entry=next((e for e in api_keys(provider) if e['id']==key_id),None)
    if entry is None:raise ValueError('unknown key')
    name=text_dialog('重命名这把 Key',entry['label'],title='重命名 Key')
    if name is None:return
    try:keystore.rename(STATE_DIR,provider,key_id,name)
    except ValueError:dialog_error('名字无效','请填写 1–24 个字符的名字。')


def set_balance_alert(provider,currency):
    """Ask for the amount under which this API's balance in this currency is told of; an empty answer turns it off."""
    key=provider+'|'+currency
    if not preferences.balance_key(key):raise ValueError('invalid balance alert')
    line=view_settings()['balanceAlerts'].get(key)
    unit={'CNY':'元','USD':'美元'}.get(currency,' %s '%currency)
    answer=text_dialog('%s 余额降到多少%s以下时提醒？留空关闭。'%(catalog.BY_KEY[provider].label,unit),'%g'%line if line else '',title='余额提醒')
    if answer is None:return
    try:preferences.update(STATE_DIR,'balance-alert',key,answer.strip().lstrip('¥$').replace(',',''))
    except ValueError:dialog_error('金额无效','请填写大于 0 的数字，或留空关闭提醒。')


def remove_api_key(provider,key_id):
    entry=next((e for e in api_keys(provider) if e['id']==key_id),None)
    if entry is None:raise ValueError('unknown key')
    if key_id=='default':return configure_connection(provider,clear=True)
    if not confirm('删除「'+entry['label']+'」？','只删除插件保存的这把 Key，不影响服务商账户。',accept='删除'):return
    keystore.remove(STATE_DIR,provider,key_id)
    try:os.unlink(cache_path(entry['cache']))
    except OSError:pass
    checks=read_cache('key-checks')
    if checks.pop(check_id(provider,key_id),None) is not None:write_json_cache(cache_path('key-checks'),checks)
    if not connection_ready(provider):preferences.update(STATE_DIR,'module',provider,'false')
    schedule_background_refresh()


def module_options(data=None):
    settings=view_settings();connections=module_connections(data)
    appearance=[{'label':label,'checked':settings['theme']==key,'radio':True,'action':['set-theme',key],'children':[]} for key,label in [('system','跟随系统'),('light','浅色'),('dark','深色')]]
    appearance.append({'label':'','separator':True,'children':[]})
    appearance.extend({'label':label,'checked':settings['appearance']==key,'radio':True,'action':['set-appearance',key],'children':[]} for key,label in [('solid','实色'),('frosted','磨砂'),('glass','玻璃')])
    appearance.append({'label':'','separator':True,'children':[]})
    # How the cards show: folded to two lines, each opened where it is.
    appearance.append({'label':'允许折叠','detail':'卡片折成两行，点卡片就地展开','symbol':'rectangle.compress.vertical','checked':settings['allowCollapse'],'action':['set-collapse','false' if settings['allowCollapse'] else 'true'],'children':[]})
    alert_rows=[{'label':'%d%%'%level if level else '关闭','checked':settings['usageAlert']==level,'radio':True,'action':['set-usage-alert',str(level)],'children':[]}
                for level in preferences.ALERT_LEVELS[1:]+(0,)]
    alert_rows.extend([{'label':'','separator':True,'children':[]},
                       {'label':'重置前提醒','detail':'每周窗口用了不到 %d%%，重置前 %d 小时提醒'%(alerts.REMINDER_UNDER,alerts.REMINDER_LEAD//3600),'checked':settings['resetReminder'],
                        'action':['set-reset-reminder','false' if settings['resetReminder'] else 'true'],'children':[]}])
    # The settings by what they are for, each a page of its own: how the panel looks, how it opens and is set up, what
    # it tells of, and the data it keeps and exports.
    appearance.append({'label':'金额显示','symbol':'yensign.circle' if settings['currency']=='CNY' else 'dollarsign.circle','value':'人民币' if settings['currency']=='CNY' else '美元',
                           'children':[{'label':'美元（$）','checked':settings['currency']=='USD','radio':True,'action':['set-currency','USD'],'children':[]},
                                       {'label':'人民币（¥）','checked':settings['currency']=='CNY','radio':True,'action':['set-currency','CNY'],'children':[]},
                                       {'label':'','separator':True,'children':[]},
                                       {'label':'汇率…','value':'%.4f · 手动'%settings['cnyRate'] if settings['cnyRate'] else '每天自动更新',
                                        'detail':'API 等值估算按这个汇率换成人民币；订阅月费与 API 实际花费仍是美元','action':['set-cny-rate'],'children':[]}]})
    general=[{'label':'菜单栏显示','symbol':'menubar.rectangle','value':MENU_BAR_LABELS[settings['menuBar']],
                           'children':[{'label':label,'checked':settings['menuBar']==key,'radio':True,'action':['set-menu-bar',key],'children':[]} for key,label in MENU_BAR_LABELS.items()]},
                          {'label':'自动更新 Starmeter','symbol':'arrow.triangle.2.circlepath','detail':'有新版本时，趁面板关着自动下载、校验并装好；设置、Key 和统计记录都保留',
                           'checked':settings['autoUpdate'],'action':['set-auto-update','false' if settings['autoUpdate'] else 'true'],'children':[]},
                          {'label':'模块与配置','section':True,'children':[]},
                          {'label':'自动检测','symbol':'sparkle.magnifyingglass','children':detection_help_entries()},
                          home_order_row(settings),
                          {'label':'高级配置文件…','symbol':'doc.text','action':['open-settings'],'children':[]},
                          {'label':'恢复默认模块','action':['reset-modules'],'children':[]}]
    alert_page=[{'label':'用量提醒','detail':'订阅窗口用到所选比例时通知一次','symbol':'bell','value':'%d%%'%settings['usageAlert'] if settings['usageAlert'] else '关闭','children':alert_rows},
                          {'label':'服务状态','detail':'每 5 分钟查一次 Claude、OpenAI、Grok Build 的官方状态页，出问题时标在卡片上','symbol':'waveform.path.ecg',
                           'checked':settings['serviceStatus'],'action':['set-service-status','false' if settings['serviceStatus'] else 'true'],'children':[]}]
    data_rows=[{'label':'保留已清理记录的用量','detail':'工具删掉旧记录后仍计入“全部”等统计','symbol':'archivebox','checked':settings['keepCleanedUsage'],'action':['set-keep-usage','false' if settings['keepCleanedUsage'] else 'true'],'children':[]},
                          {'label':'导出用量','symbol':'square.and.arrow.up','value':RANGES[selected_range()],
                           'children':[{'label':'CSV（每天每个工具一行）…','action':['export-usage','csv'],'children':[]},{'label':'JSON…','action':['export-usage','json'],'children':[]}]}]
    # The settings first, a group of their own like the modules' below.
    options=[{'label':'设置','section':True,'children':[]},
             {'label':'外观','symbol':'circle.lefthalf.filled','children':appearance},
             {'label':'通用','symbol':'slider.horizontal.3','children':general},
             {'label':'提醒','symbol':'bell','children':alert_page},
             {'label':'数据','symbol':'externaldrive','children':data_rows},
             devices_row()];group=None
    for key,label,category in preferences.MODULES:
        if category!=group:
            options.append({'label':catalog.GROUP_LABELS.get(category,category),'section':True,'children':[]});group=category
        enabled=key in settings['visible']
        connection=connections.get(key,{});toggle=['set-module',key,'false' if enabled else 'true']
        # A module's page leads with the switch the grid's checkbox is: whether it shows on the homepage.
        page=list(connection.get('children',[]))
        if page:page[0:0]=[{'label':'在主页显示','checked':enabled,'action':list(toggle),'children':[]},{'label':'','separator':True,'children':[]}]
        row=dict({'label':label,'checked':enabled,'action':toggle,'children':page},**module_icon(key))
        if connection.get('value'):row['value']=connection['value']
        options.append(row)
    return options


def module_menu_lines():
    rows=[item('主页模块',sfimage='square.grid.2x2')]
    def append(entries,level):
        for entry in entries:
            if entry.get('separator'):rows.append('-'*(2*level+3))
            elif entry.get('section'):rows.append(item(entry['label'],level=level,color=MUTED,size=10))
            elif entry.get('children'):
                rows.append(item(entry['label']+(' · '+entry['value'] if entry.get('value') else ''),level=level))
                if (entry.get('action') or [''])[0]=='set-module':rows.append(item('显示在主页',level=level+1,checked=entry['checked'],**act(*entry['action'])))
                append(entry['children'],level+1)
            elif entry.get('action'):rows.append(item(entry['label'],level=level,checked=entry.get('checked',False),**act(*entry['action'])))
            else:rows.append(item(entry['label'],level=level,size=11))
    append(module_options(),1)
    return rows


# ---------------------------------------------------------------------------
# API keys: the classic connection plus any number of named keys
# ---------------------------------------------------------------------------
CURRENCY_SYMBOLS = {'CNY': '¥', 'USD': '$'}


def named_keys(provider):
    return memoized(('keys',provider),lambda:keystore.entries(STATE_DIR,provider))


def api_keys(provider):
    """The classic connection (if configured) first, then the keys added in the panel."""
    rows=[]
    if default_ready(provider):
        envkey=next((name for name in catalog.credential_names(provider) if accounts.credential(name)),None)
        path=os.path.abspath(os.path.expanduser(os.environ[envkey+'_FILE'])) if envkey and os.environ.get(envkey+'_FILE') and not os.environ.get(envkey) else None
        source='环境变量 '+envkey if envkey and os.environ.get(envkey) else CONFIG_FILE if provider=='deepseek' and not envkey else path
        rows.append({'id':'default','label':keystore.default_label(STATE_DIR,provider),'options':{},
                     'cache':'provider_quotas' if provider=='deepseek' else provider,'source':source})
    for entry in named_keys(provider):
        rows.append(dict(entry,cache=provider+'@'+entry['id'],source=str(keystore.secret_path(STATE_DIR,provider,entry['id']))))
    return rows


def entry_secret(provider,key_id):
    if key_id!='default':return keystore.secret(STATE_DIR,provider,key_id)
    if provider=='deepseek' and not (os.environ.get('DEEPSEEK_API_KEY') or os.environ.get('DEEPSEEK_API_KEY_FILE')):return opencodex_deepseek_key()
    return next((value for value in (accounts.credential(name) for name in catalog.credential_names(provider)) if value),'')


def check_id(provider,key_id):
    return provider if key_id=='default' else provider+'@'+key_id


def key_fingerprint(provider,key_id='default'):
    """Irreversible marker of the configured key, so a check never outlives a key change."""
    secret=entry_secret(provider,key_id)
    return hashlib.sha256(secret.encode()).hexdigest()[:16] if secret else ''


def key_check(provider,key_id='default'):
    row=read_cache('key-checks').get(check_id(provider,key_id))
    return row if isinstance(row,dict) and row.get('key') and row['key']==key_fingerprint(provider,key_id) else None


def dispatch_key_check(*args):
    if DESKTOP is not None:DESKTOP.submit_test(*args)
    else:test_api_key(*args)


def test_api_key(provider,key_id='default'):
    secret=entry_secret(provider,key_id) if provider in accounts.KEY_CHECKS else ''
    if not secret:raise ValueError('invalid key check')
    checks=read_cache('key-checks');checks['schema']=1
    checks[check_id(provider,key_id)]=dict(accounts.check_key(provider,secret),checkedAt=time.time(),key=key_fingerprint(provider,key_id))
    write_json_cache(cache_path('key-checks'),checks)


def money_text(amount,currency):
    if currency=='Credits':return credits_amount(amount)+' Credits'
    return CURRENCY_SYMBOLS.get(currency,currency+' ')+'%.2f'%amount


def key_value(provider,entry,data):
    """What one key shows: its balance, else its spend, else what a key check proved."""
    payload=data.get(entry['cache']) or {};failed=refresh_failed(data.get(entry['cache']+'_error'))
    if provider=='deepseek' and entry['id']=='default':
        text,amount=deepseek_balance(data)
        if amount is not None:
            currency={'$':'USD'}.get(text[:1],'CNY')
            return {'text':'余额 '+money_text(amount,currency),'amount':amount,'currency':currency,'kind':'balance','failed':failed,'at':payload.get('_fetchedAt')}
    if isinstance(payload.get('balance'),(int,float)):
        return {'text':'余额 '+money_text(payload['balance'],payload.get('currency','USD')),'amount':payload['balance'],'currency':payload.get('currency','USD'),'kind':'balance','failed':failed,'at':payload.get('_fetchedAt')}
    if isinstance(payload.get('monthCost'),(int,float)):
        return {'text':'本月已用 '+money_text(payload['monthCost'],'USD'),'amount':payload['monthCost'],'currency':'USD','kind':'spend','failed':failed,'at':payload.get('_fetchedAt')}
    check=key_check(provider,entry['id']) if provider in accounts.KEY_CHECKS else None
    if check and check.get('valid') is False:return {'text':'Key 无效'}
    if payload.get('permission') is False:return {'text':'无花费权限'}
    if provider in KEY_TTLS:
        return {'text':'刷新失败' if failed else payload['state'] if payload.get('state') not in (None,'已同步') else '待同步'}
    if provider in accounts.KEY_CHECKS:
        return {'text':{True:'Key 有效',False:'Key 无效'}.get(check.get('valid'),'测试未完成') if check else '待测试'}
    return {'text':'已配置'}


ACCOUNT_OPTIONS={'qoder-api':('org','QODER_CN_ORG_ID'),'grok':('team','XAI_TEAM_ID')}


def key_account(provider,entry):
    """Which account a key's figure belongs to, so keys of one account count once in the homepage total.
    Qoder CN and Grok keys name their organization or team. DeepSeek, Kimi and Claude tell no account:
    such a key counts as its own ('key', id), so two keys of one such account are both added."""
    option,env=ACCOUNT_OPTIONS.get(provider,(None,None))
    owner=str((entry.get('options') or {}).get(option) or (os.environ.get(env,'') if env and entry['id']=='default' else '')).strip()
    return (option,owner) if owner else ('key',entry['id'])


def counted_values(values):
    """One figure per account: the freshest successful reading among that account's keys."""
    accounts_seen={}
    for v in values:accounts_seen.setdefault(v.get('account',id(v)),[]).append(v)
    return [max(group,key=lambda v:(not v.get('failed'),v.get('at') or 0)) for group in accounts_seen.values()]


def api_badge(values):
    """Homepage total: balances or spend summed per currency and account, followed by how many keys it covers
    when there are several, as "余额 ¥12.00 (3)"; otherwise the shared key state."""
    if not values:return '未配置'
    for kind,prefix in (('balance','余额 '),('spend','本月已用 ')):
        read=[v for v in values if v.get('kind')==kind]
        if not read:continue
        rows=counted_values(read);totals={}
        for v in rows:totals[v['currency']]=totals.get(v['currency'],0)+v['amount']
        count=' (%d)'%len(read) if len(read)>1 else ''
        return with_failure(prefix+' · '.join(money_text(a,c) for c,a in totals.items())+count,True,any(v.get('failed') for v in rows))
    texts={v['text'] for v in values}
    return texts.pop() if len(texts)==1 else '%d 把 Key'%len(values)


def key_lines(provider,entry,data,level):
    """One key's own rows: details, refresh state, check, where it is stored, rename and delete."""
    payload=data.get(entry['cache']) or {};error=data.get(entry['cache']+'_error');rows=[]
    symbol=lambda amount:money_text(amount,payload.get('currency','USD'))
    for field,name in (('cash','现金'),('voucher','代金券')):
        if isinstance(payload.get(field),(int,float)):rows.append(item(name,level=level,badge=symbol(payload[field])))
    if isinstance(payload.get('todayCost'),(int,float)):rows.append(item('今天已用（UTC）',level=level,badge=money_text(payload['todayCost'],'USD')))
    if isinstance(payload.get('packages'),int):
        # The balance is the organization's shared add-on pool; members' plan Credits are separate.
        rows.append(item('组织共享加购 Credits',level=level,badge='%d 个有效资源包'%payload['packages'],paneldetail='不含成员各自的套餐 Credits'))
        if entry.get('options',{}).get('org') or (entry['id']=='default' and os.environ.get('QODER_CN_ORG_ID')):
            rows.append(item('组织 ID',level=level,badge=entry.get('options',{}).get('org') or os.environ.get('QODER_CN_ORG_ID'),color=MUTED,size=10))
    if payload.get('permission') is False:
        rows.append(item(payload.get('state','没有查看花费的权限'),level=level,color=WARN,size=10,
                         paneldetail='需要管理员 Key（sk-ant-admin…），个人组织需先转为团队组织' if payload.get('reason')!='workspace' else '这把 Key 绑定了 Workspace，换用管理员 Key（sk-ant-admin…）'))
    if provider in KEY_TTLS:rows.append(refresh_row(provider,payload,error,level))
    if provider in accounts.KEY_CHECKS:
        check=key_check(provider,entry['id'])
        rows.append(item('测试 Key',level=level,badge=(check['state']+' · '+freshness({'_fetchedAt':check['checkedAt']}).replace('更新','')) if check else '未测试',
                         **act('test-api-key',provider,entry['id'])))
    if entry.get('source'):rows.append(item('来源',level=level,paneldetail=entry['source'],color=MUTED,size=10))
    rows.append(item('重命名…',level=level,**act('rename-api-key',provider,entry['id'])))
    # A key read from OpenCodex's own config is not ours to delete.
    if entry.get('source')!=CONFIG_FILE:rows.append(item('删除…',level=level,color=BAD,**act('remove-api-key',provider,entry['id'])))
    return rows


def portal_service_lines(key):
    """Subscriptions without a quota API: a manual, unverified mark and the official page."""
    service=catalog.BY_KEY[key];configured=connection_ready(key)
    return [item(service.label,badge='已标记' if configured else '未配置',**brand_icon(key)),
            item('手动标记，未验证',level=1,color=MUTED,size=10),
            item('清除标记' if configured else '标记为已订阅',level=1,**act('set-subscription',key,'false' if configured else 'true')),
            item('打开订阅管理',level=1,href=service.url,sfimage='arrow.up.right')]


def provider_account_lines(key,data):
    """MiniMax plan quota: share already used per window, like every other subscription."""
    service=catalog.BY_KEY[key];payload=data.get(key) or {};error=data.get(key+'_error');failed=refresh_failed(error)
    windows=[w for w in payload.get('windows',[]) if known_share(w) and (not w.get('resetsAt') or w['resetsAt']>time.time())]
    most=max((100-w['remaining'] for w in windows),default=None)
    badge=used_text(most) if windows else '待刷新' if payload.get('windows') else payload.get('state','待同步') if connection_ready(key) else '未配置'
    rows=[item(service.label,badge=with_failure(badge,bool(windows),failed),**brand_icon(key),panelusagelevel=usage_level(most,failed) if windows else None)]
    for w in windows:
        rows.append(item(w['name'],level=1,badge=used_text(100-w['remaining']),panelusagelevel=usage_level(100-w['remaining'],failed),
                         paneldetail=window_detail(100-w['remaining'],w.get('resetsAt'),minimax_span(w),payload.get('_fetchedAt'),failed)))
    rows.append(refresh_row(key,payload,error) if connection_ready(key) else item('选择密钥文件…',level=1,**act('configure-connection',key)))
    rows.append(item('打开用量与账单',level=1,href=service.url,sfimage='arrow.up.right'))
    return rows


def api_values(provider,data):
    """Each key and what it shows, its figure tagged with the account it belongs to."""
    keys=api_keys(provider);values=[key_value(provider,e,data) for e in keys]
    for entry,value in zip(keys,values):
        value['label']=entry['label']
        if value.get('kind'):value['account']=key_account(provider,entry)
    return keys,values


CURRENCY_NAMES={'CNY':'人民币','USD':'美元','Credits':'Credits '}


def balance_currencies(provider,keys,values):
    """The currencies this API's keys hold; a Kimi key's site tells it before the first reading."""
    def currency(entry,value):
        if value.get('kind')=='balance':return value['currency']
        if provider=='kimi-api':
            return accounts.MOONSHOT_HOSTS.get((entry.get('options') or {}).get('region') or (os.environ.get('MOONSHOT_REGION') or '').strip() or 'china',(None,'CNY'))[1]
        return catalog.BALANCE_CURRENCIES[provider]
    return list(dict.fromkeys(currency(e,v) for e,v in zip(keys,values)))


def api_lines(provider,data):
    service=catalog.BY_KEY[provider];keys,values=api_values(provider,data);first={}
    for entry,value in zip(keys,values):
        if value.get('account'):first.setdefault(value['account'],entry)
    rows=[item(service.label,badge=api_badge(values),**brand_icon(provider))]
    for entry,value in zip(keys,values):
        same=first.get(value.get('account'))
        # The key reads an organization or team an earlier key already counts; say so where the homepage total would surprise.
        note=None if same in (None,entry) else '与「%s」同一%s，主页合计只算一次'%(same['label'],{'org':'组织','team':'Team'}[value['account'][0]])
        rows.append(item(entry['label'],level=1,badge=value['text'],paneldetail=note))
        rows.extend(key_lines(provider,entry,data,2))
    rows.append(item('添加 Key…',level=1,sfimage='plus',**act('add-api-key',provider)))
    if provider in catalog.BALANCE_APIS and keys:
        # One line per currency: Kimi's China and international sites hold yuan and dollars.
        currencies=balance_currencies(provider,keys,values);lines=view_settings()['balanceAlerts']
        for currency in currencies:
            line=lines.get(provider+'|'+currency)
            rows.append(item('余额提醒…' if len(currencies)==1 else CURRENCY_NAMES.get(currency,currency)+'余额提醒…',level=1,sfimage='bell',
                             badge='低于 '+money_text(line,currency) if line else '关闭',**act('set-balance-alert',provider,currency)))
    rows.append(item('打开用量与账单',level=1,href=service.url,sfimage='arrow.up.right'))
    return rows


def refresh_failed(error):
    """A real failed attempt, not a cache that is merely due or still loading."""
    return bool(error and error[1]!=PENDING_READ)


def with_failure(badge,has_data,failed):
    # Values stay put while refreshing; only a real failure is marked, and plainly.
    if not failed:return badge
    return badge+' · 刷新失败' if has_data else '刷新失败'


def refresh_row(source,payload,error,level=1):
    failed=refresh_failed(error)
    state='刷新失败' if failed else freshness(payload)
    detail=(str(error[1])+('\n保留最近一次成功的数据 · '+freshness(payload) if payload.get('_fetchedAt') else '')) if failed else None
    return refresh_now_row(act('refresh-now',source),state,detail,failed,level)


def refresh_now_row(action,badge,detail,failed,level=1):
    """立即刷新, where a page says when its figures were read: the source read again on a click, the row turning till
    the reading is in; beside it when the figures were read or 刷新失败 in orange, and under it why."""
    return item('立即刷新',level=level,sfimage='arrow.clockwise',badge=badge,paneldetail=detail,panelusagelevel='warning' if failed else None,**action)


def panel_entries(lines):
    """Reuse the existing menu's labels, hierarchy and callback arguments."""
    roots, parents = [], {}
    for line in lines:
        if not line:
            continue
        if set(line) == {"-"}:
            level = max(0, (len(line) - 3) // 2)
            entry = {"label": "", "separator": True, "children": []}
        else:
            level = 0
            while line.startswith("--"):
                level += 1
                line = line[2:]
            label, _, options = line.partition(" | ")
            attrs = dict(part.split("=", 1) for part in shlex.split(options) if "=" in part)
            entry = {"label": label.strip(), "children": []}
            image = attrs.get("templateimage") or attrs.get("image")
            if image:
                entry.update(image=image, template=bool(attrs.get("templateimage")))
            elif attrs.get("sfimage"):
                entry["symbol"] = attrs["sfimage"]
            if attrs.get("panelsection")=="true":entry["section"]=True
            if attrs.get("panelattention")=="true":entry["attention"]=True
            if attrs.get('panelusagelevel') in ('normal','warning','critical'):entry['usageLevel']=attrs['panelusagelevel']
            try:
                if 'panelshare' in attrs:entry['share']=min(1.0,max(0.0,float(attrs['panelshare'])/100))
            except ValueError:pass
            if attrs.get('panelsharelevel') in ('normal','warning','critical'):entry['shareLevel']=attrs['panelsharelevel']
            if attrs.get('panelstatus') in STATUS_LIGHTS:entry['statusLight']=attrs['panelstatus']
            if attrs.get('panelradio') in ('on','off'):entry.update(radio=True,checked=attrs['panelradio']=='on')
            if attrs.get("badge"):
                entry["value"] = attrs["badge"]
            if attrs.get("panelfallback"):
                entry["fallbacks"] = attrs["panelfallback"].split(FALLBACK)
            if attrs.get("panelgauges"):
                bars=[]
                for bar in attrs["panelgauges"].split(FALLBACK):
                    fields=bar.split(GAUGE_FIELD)
                    try:bars.append({'label':fields[0],'used':float(fields[1]),'level':fields[2],'place':int(fields[3])})
                    except (IndexError,ValueError):continue
                    if len(fields)>4 and fields[4]:bars[-1]['group']=fields[4]
                    marks=[{'image':image,'template':template=='1'} for image,_,template in (mark.rpartition(':') for mark in (fields[5] if len(fields)>5 else '').split(',')) if _]
                    if marks:bars[-1]['marks']=marks
                if bars:entry["gauges"]=bars
            if attrs.get("paneldetail"):
                entry["detail"] = attrs["paneldetail"]
            if attrs.get("panelkey"):entry["key"] = attrs["panelkey"]
            if attrs.get("paneleffort"):entry["effort"] = attrs["paneleffort"]
            if attrs.get("paneltool"):entry["tool"] = attrs["paneltool"]
            if attrs.get("href"):
                entry["href"] = attrs["href"]
            if attrs.get("param2") == "--action" and attrs.get("param3"):
                entry["action"] = [attrs["param" + str(i)] for i in range(3, 20) if "param" + str(i) in attrs]
            if level and label.startswith(("●", "○", "?")) and attrs.get("tooltip"):
                # The panel draws the status light; the text mark is only for SwiftBar's own menu.
                entry["label"] = re.sub(r"\s{2,}", " · ", label[1:].strip()).split(" · ")[0]
                entry["detail"] = attrs["tooltip"]
        target = parents.get(level - 1, {}).get("children", roots) if level else roots
        target.append(entry)
        parents[level] = entry
        for key in list(parents):
            if key > level:
                del parents[key]
    return roots


def panel_title(line):
    if not os.path.isdir(PANEL_APP):
        return line
    options = act("panel")
    options.pop("refresh", None)
    return line + " " + " ".join(as_option(key, value) for key, value in options.items())


def add_usage(parts):
    """Tallies of one source's records added up: summary fields, models, days and hours."""
    total={'summary':{},'models':{},'days':{},'hours':{}};first=[p['firstActivityAt'] for p in parts if p.get('firstActivityAt') is not None]
    def add(target,row,skip=()):
        for k,v in row.items():
            if k not in skip and isinstance(v,(int,float)) and not isinstance(v,bool):target[k]=target.get(k,0)+v
    for part in parts:
        add(total['summary'],part.get('summary') or {},('coverageRatio','sessions'))
        for field,key in (('models','model'),('days','date'),('hours','timestamp')):
            for row in part.get(field) or []:add(total[field].setdefault(row.get(key),{key:row.get(key)}),row,(key,))
    summary=total['summary']
    summary['coverageRatio']=(summary.get('requests',0)-summary.get('unpricedRequests',0))/max(1,summary.get('requests',0))
    return {'summary':summary,'models':list(total['models'].values()),'days':list(total['days'].values()),'hours':list(total['hours'].values()),'firstActivityAt':min(first) if first else None}


# The homepage's Harness cards can be grouped another way than one per tool.
GROUPINGS={'tool':'工具','model':'模型','project':'项目'}
# Gateways don't know which project a request came from; the clients behind them do.
GATEWAYS=('opencodex','magpie')
# Whose mark and colour a model's card takes: the tool or brand its name starts with.
MODEL_MAKERS=(('claude','claude'),('gpt','codex'),('chatgpt','codex'),('codex','codex'),('o1','codex'),('o3','codex'),('o4','codex'),
              ('gemini','gemini'),('deepseek','deepseek-harness'),('kimi','kimi-api'),('moonshot','kimi-api'),('grok','grok'),
              ('minimax','minimax'),('abab','minimax'),('qwen','qoder'),('qfmodel','qoder'),('qoder','qoder'),('composer','cursor'),('cursor','cursor'))

def model_key(name):
    """One name per model across tools: lower case, without a provider's path or a date stamp."""
    name=str(name or '').strip().lower().rsplit('/',1)[-1]
    return re.sub(r'[-@]20[0-9]{6}$','',name) or '未知模型'

def model_title(key):
    """A model card's name: Claude's family and version (claude-opus-5-5 → Claude Opus 5.5), other names as they are."""
    match=re.match(r'claude-(opus|sonnet|haiku|fable)-(.+)$',key)
    return 'Claude '+match.group(1).capitalize()+' '+match.group(2).replace('-','.') if match else key

GROUP_FIELDS=('tokens','cost','requests','unpriced','output','credits','cached','inputs')

def group_add(groups, key, tool, row):
    """Add one model or project row of a tool to its group."""
    def num(name):
        try:return max(0.0,float(row.get(name) or 0))
        except (TypeError,ValueError):return 0.0
    g=groups.setdefault(key,dict({field:0.0 for field in GROUP_FIELDS},tools={},tool_tokens={}))
    tokens=num('totalTokens')
    for field,value in (('tokens',tokens),('cost',num('estimatedCostUsd')),('requests',num('requests')),('unpriced',num('unpricedRequests')),
                        ('output',num('outputTokens')),('credits',num('credits')),('cached',num('cacheReadInputTokens') or num('cachedInputTokens')),
                        ('inputs',num('cacheEligibleInputTokens') if 'cacheEligibleInputTokens' in row else num('inputTokens'))):g[field]+=value
    g['tools'][tool]=g['tools'].get(tool,0.0)+(tokens or num('credits'))
    g['tool_tokens'][tool]=g['tool_tokens'].get(tool,0.0)+tokens

def group_card(card_id, name, mark, accent, g):
    """A model or project card in the shape of a tool's, with the tools that make it up as its rows."""
    requests=int(g['requests']);unpriced=int(g['unpriced'])
    # Each tool in its own unit, its share of its own kind: Token for the ones that log it, Credits for the ones that
    # count only those; the Token ones first (R6-1).
    rows=[(tool,g['tool_tokens'][tool],False) if g['tool_tokens'].get(tool) else (tool,amount,True) for tool,amount in g['tools'].items()]
    totals={kind:sum(amount for _,amount,credit in rows if credit==kind) or 1 for kind in (False,True)}
    tools=[{'name':tool[1] if isinstance(tool,tuple) else tool,'tokens':0 if credit else amount,'share':min(1,amount/totals[credit]),**({'credits':amount} if credit else {})}
           for tool,amount,credit in sorted(rows,key=lambda row:(row[2],-row[1]))[:3]]
    priced=requests>unpriced
    return {'id':card_id,'name':name,**mark,'accent':accent,'subtitle':'','status':'已同步' if priced or g['credits'] else '费用待定价','available':True,
            'credits':g['credits'] or None,'clients':None,'cost':g['cost'] if priced else None,'tokens':g['tokens'],'requests':requests,'output':g['output'],
            'cache':min(1,g['cached']/g['inputs']) if g['inputs'] else None,'coverage':None,'sessions':0,'unpriced':unpriced,
            'models':tools,'history':[],'summaryIncluded':False,
            'priceNote':'%d 次未定价'%unpriced if 0<unpriced<requests and not g['credits'] else None}

def ranked_groups(groups):
    """Groups with requests, the costliest first: every one of them, the panel lists five and the rest a tap away."""
    order=sorted((k for k,g in groups.items() if g['requests']),key=lambda k:(-groups[k]['cost'],-groups[k]['tokens'],-groups[k]['credits']))
    return [(k,groups[k]) for k in order]

def model_cards(selected, counting):
    """One card per model across every tool, as Summary counts: a request a gateway also logged counts once.
    Under each card, the tools that used the model by their share of its tokens."""
    groups={}
    for source,label,_ in selected:
        usage=counting[source]['usage']
        if not usage or usage.get('error'):continue
        for row in usage.get('models') or []:group_add(groups,model_key(row.get('model')),label,row)
    cards=[]
    for key,g in ranked_groups(groups):
        maker=next((tool for prefix,tool in MODEL_MAKERS if key.startswith(prefix)),None)
        cards.append(group_card('model:'+key,model_title(key),module_icon(maker) if maker else {'symbol':'cpu'},maker,g))
    return cards


def project_cards(selected):
    """One card per project across the clients that record where they ran, from each client's own records:
    gateways don't know the project, so a request that passed one counts here from its client. Requests
    whose tool keeps no project go to 未标注项目, last."""
    groups={}
    for source,label,usage in selected:
        if source in GATEWAYS or not usage.get('summary') or usage.get('error'):continue
        # A tool that keeps no project lands in 未标注项目 whole.
        for row in usage.get('projects') or [dict(usage['summary'],project='')]:group_add(groups,str(row.get('project') or ''),(source,label),row)
    unmarked=groups.pop('',None)
    def lead(g):return max(g['tools'].items(),key=lambda item:item[1])[0][0]
    cards=[group_card('project:'+key,key,{'symbol':'folder'},lead(g),g) for key,g in ranked_groups(groups)]
    if unmarked and unmarked['requests']:cards.append(group_card('project:','未标注项目',{'symbol':'questionmark.folder'},lead(unmarked),unmarked))
    return cards


def summary_usage(selected):
    """What Summary adds for each selected source. A gateway (OpenCodex, Magpie) and the client that sent a
    request through it both log that request; matched request by request, Summary adds only the client's
    records no gateway logged, and the gateway counts the rest. 'usage' is None when Summary adds nothing."""
    available={source for source,_,usage in selected if usage.get('summary') and not usage.get('error')}
    result={}
    for source,_,usage in selected:
        carried={name:n for name,n in (usage.get('carried') or {}).items() if n and name.lower() in available}
        # A gateway with nothing to show can't count what it carried, so the client counts those again.
        missing=[part for name,part in (usage.get('carriedParts') or {}).items() if name not in carried]
        counted=add_usage([usage['counted']]+missing) if usage.get('counted') and missing else usage.get('counted') or {}
        # Without OpenCodex's own log the proxy stays the summary authority for the local ChatGPT records.
        if source=='codex' and 'opencodex' in available and not usage.get('proxyMatched'):entry={'usage':None,'proxy':True}
        elif carried and not (counted.get('summary') or {}).get('requests'):entry={'usage':None}
        else:entry={'usage':counted if carried else usage}
        result[source]=dict(entry,carried=carried,counted=counted if carried else None)
    return result


# Ranges whose chart goes by the hour.
SHORT_RANGES=('today','yesterday','24h')
# Ranges whose heatmap goes by the hour; the rest go by the day.
HOURLY_RANGES=('today','yesterday','24h','7d','week')
WEEKDAYS=('Mon','Tue','Wed','Thu','Fri','Sat','Sun')

def heatmap_cells(key, now, used):
    """The heatmap's squares for a range, in reading order, as (key into the figures, label, still to come),
    with the number of columns and a short name for each row, set beside it like the chart's axis labels.
    Today, yesterday and 24 hours are a row of hours, 7 days and this week a row of hours per day (this week only up to
    today), 30 days and this month a row of days, and 全部 rows of 30 days, as many as reach back to the first day used."""
    zone=now.tzinfo;day=now.replace(hour=0,minute=0,second=0,microsecond=0)
    def name(d):return '%d月%d日 %s'%(d.month,d.day,WEEKDAYS[d.weekday()])
    if key in HOURLY_RANGES:
        if key=='24h':
            # The trend and heatmap include both partial hours and the 23 whole ones between them.
            start=now.timestamp()-86400
            base=math.floor(start/3600)*3600
            moments=[datetime.fromtimestamp(max(start,base+3600*i),zone) for i in range(25)]
            return [(base+3600*i,name(m)+' %02d:%02d'%(m.hour,m.minute),False) for i,m in enumerate(moments)],25,['24小时']
        first=day-timedelta(days={'today':0,'yesterday':1,'7d':6,'week':day.weekday()}[key])
        # A row is one of the zone's days of its wall-clock hours, each square keyed by that day and hour (as
        # heatmap_payload files the rows): on the day the clocks go forward its 02:00 is empty, on the day they go back
        # its 01:00 holds both.
        rows={'today':1,'yesterday':1,'7d':7,'week':day.weekday()+1}[key]
        moments=[(first+timedelta(days=d)).replace(hour=h) for d in range(rows) for h in range(24)]
        names={'today':['今天'],'yesterday':['昨天']}.get(key) or [WEEKDAYS[(first+timedelta(days=d)).weekday()] for d in range(rows)]
        return [((m.date().isoformat(),m.hour),name(m)+' %02d:00'%m.hour,m>now) for m in moments],24,names
    if key=='30d':first,count=day-timedelta(days=29),30
    elif key=='month':first,count=day.replace(day=1),calendar.monthrange(day.year,day.month)[1]
    else:
        start=day-timedelta(days=HEATMAP_DAYS-1)
        since=[d for d in used if d>=start.date().isoformat()]
        span=(day.date()-datetime.strptime(min(since),'%Y-%m-%d').date()).days+1 if since else 1
        count=min(HEATMAP_DAYS,-(-span//HEATMAP_ROW)*HEATMAP_ROW);first=day-timedelta(days=count-1)
    dates=[(first+timedelta(days=i)).date() for i in range(count)]
    if key=='all':
        # A row is named for the month it starts in, once per month.
        starts=[dates[i].month for i in range(0,count,HEATMAP_ROW)]
        names=['%d月'%m if i==0 or m!=starts[i-1] else '' for i,m in enumerate(starts)]
    else:names=['30天' if key=='30d' else '%d月'%day.month]
    return [(d.isoformat(),name(d),d>day.date()) for d in dates],(HEATMAP_ROW if key=='all' else count),names


# Ranges long enough for a run of days in a row to mean something.
STREAK_RANGES=('7d','week','30d','month','all')

def streak_text(days, today):
    """Days in a row with usage, as Summary counts it: the run up to today (or yesterday, while today is still
    empty) and the longest in the range. Nothing to say below two days."""
    used=sorted(datetime.strptime(d,'%Y-%m-%d').date() for d in days)
    longest=run=0;previous=None
    for d in used:
        run=run+1 if previous is not None and (d-previous).days==1 else 1;longest=max(longest,run);previous=d
    present=set(used);current=0;cursor=today if today in present else today-timedelta(days=1)
    while cursor in present:current+=1;cursor-=timedelta(days=1)
    if longest<2:return None
    return '连续 %d 天 · 最长 %d 天'%(current,longest) if current>=2 else '最长连续 %d 天'%longest


def heatmap_payload(bundle, key, now, selected, error=None, start=None, end=None):
    """The squares under Summary for the selected range, counted as Summary counts them.
    The rows are real hours as the sources count them (each begins on the hour, UTC); the squares of a calendar range are
    the zone's own hours. A row goes to the zone's hour most of it falls in (its middle), kept within the range [start,
    end]: where the zone is half an hour off, the hour half before the range begins or half after it ends holds only the
    range's part, which belongs to its first or last square."""
    hourly=key in HOURLY_RANGES;totals={};partial=False;days=set()
    if start is None or end is None:start,end=range_bounds(key,now)
    def local_hour(stamp):
        at=datetime.fromtimestamp(min(max(stamp+1800,start),max(end-1,start)),now.tzinfo)
        return (at.date().isoformat(),at.hour)
    for part in summary_usage(selected).values():
        usage=part['usage'] or {}
        days.update(str(row.get('date',''))[:10] for row in usage.get('days') or [] if float(row.get('totalTokens') or 0)>0 or int(row.get('requests') or 0)>0)
        rows=usage.get('hours' if hourly else 'days') or []
        # A source whose hours couldn't be read (OpenCodex's timeline) leaves the squares short.
        if hourly and not rows and (usage.get('summary') or {}).get('requests'):partial=True
        for row in rows:
            if key=='24h':slot=int(row.get('timestamp') or 0)//3600*3600
            elif hourly:slot=local_hour(int(row.get('timestamp') or 0)//3600*3600)
            else:slot=str(row.get('date',''))[:10]
            t=totals.setdefault(slot,[0.0,0,0.0,0])
            t[0]+=max(0.0,float(row.get('totalTokens') or 0));t[1]+=int(row.get('requests') or 0)
            t[2]+=max(0.0,float(row.get('estimatedCostUsd') or 0));t[3]+=int(row.get('unpricedRequests') or 0)
    used=[slot for slot,t in totals.items() if t[0]>0 or t[1]>0] if not hourly else []
    anchor=datetime.fromtimestamp(end,now.tzinfo) if key=='24h' else now
    cells,columns,names=heatmap_cells(key,anchor,used)
    values=[totals.get(slot,[0.0,0,0.0,0]) for slot,_,_ in cells]
    status='' if bundle else ('数据暂不可用' if refresh_failed(error) else '待同步')
    return {'columns':columns,'rowLabels':names,'labels':[label for _,label,_ in cells],'tokens':[t[0] for t in values],'requests':[t[1] for t in values],
            'costs':[round(t[2],6) for t in values],'unpriced':[t[3] for t in values],'future':sum(1 for _,_,later in cells if later),
            'streak':streak_text(days,now.date()) if key in STREAK_RANGES and bundle else None,
            'status':status,'notice':'部分小时数据不可用' if partial else '','hint':'每格 1 小时' if hourly else '每格 1 天'}


def dashboard_payload(data):
    def number(value):
        try:
            value=float(value)
            return value if 0<=value<1e20 else 0.0
        except (TypeError,ValueError):return 0.0
    now=usage_now();key=data.get('displayed_range') or selected_range();bundle=data.get('range_usage') or {}
    if bundle.get('range')!=key:bundle={}
    start,end=range_bounds(key,now)
    start=bundle.get('start',start);end=bundle.get('end',end)
    selected=[(k,label,bundle.get(k) or {}) for k,label,category in preferences.MODULES if k in preferences.USAGE and module_enabled(k)]
    usage_sources=[u for k,_,u in selected]
    oc=bundle.get('opencodex') or {};cc=bundle.get('claude') or {}
    short=key in SHORT_RANGES
    if short:
        first=int(start//3600)*3600;last=int(end//3600)*3600
        slots=list(range(first,last+1,3600))
        labels=[datetime.fromtimestamp(stamp,now.tzinfo).strftime('%H:%M') for stamp in slots]
        if labels:labels[0]=datetime.fromtimestamp(start,now.tzinfo).strftime('%H:%M');labels[-1]=datetime.fromtimestamp(end,now.tzinfo).strftime('%H:%M')
        span=datetime.fromtimestamp(start,now.tzinfo).strftime('%m/%d %H:%M')+'–'+datetime.fromtimestamp(end,now.tzinfo).strftime('%H:%M' if key=='today' else '%m/%d %H:%M')
        period=[datetime.fromtimestamp(stamp,now.tzinfo).strftime('%Y-%m-%dT%H:%M') for stamp in (start,end)]
        if key=='yesterday':
            # A whole day: it ends at 24:00 and is written as its date.
            if labels:labels[-1]='24:00'
            day=datetime.fromtimestamp(start,now.tzinfo).date();span=day.strftime('%m/%d');period=[day.isoformat()]*2
    else:
        last=datetime.fromtimestamp(end,now.tzinfo).date()
        earliest=[str(day.get('date',''))[:10] for payload in usage_sources for day in payload.get('days',[]) if day.get('date') and (number(day.get('requests'))>0 or number(day.get('totalTokens'))>0)]
        first=datetime.fromtimestamp(start,now.tzinfo).date() if start else (datetime.strptime(min(earliest),'%Y-%m-%d').date() if earliest else last)
        # The days the figures cover; the chart shows at most the last 366 of them.
        period=[first.isoformat(),last.isoformat()]
        first=max(first,last-timedelta(days=365))
        slots=[(first+timedelta(days=n)).isoformat() for n in range((last-first).days+1)]
        labels=[day[5:].replace('-','/') for day in slots]
        span=labels[0]+'–'+labels[-1]
    # One shared bucket layout for both sources. Never mix a previous selection with the new heading.
    def price_note(row):
        """A model the price tables don't know yet says so, or its estimate reads as the whole cost. Credits are
        Qoder's own unit and never priced, so those rows say nothing."""
        missing=int(number(row.get('unpricedRequests')))
        if missing<=0 or number(row.get('credits')):return None
        return '未定价' if missing>=int(number(row.get('requests'))) else '%d 次未定价'%missing
    def provider(pid,label,usage,subtitle,status):
        summary=usage.get('summary') or {};available=bool(summary) and not usage.get('error')
        total=number(summary.get('totalTokens'));models=usage.get('models') or [];credits=number(summary.get('credits'))
        # Qoder CN plan requests log Credits with no tokens; rank and share those models by Credits instead.
        weight=(lambda r:number(r.get('totalTokens'))) if total or not credits else (lambda r:number(r.get('credits')))
        scale=max(1e-9,sum(weight(r) for r in models)) if not total and credits else max(1,total)
        model_rows=[dict({'name':str(row.get('model') or '未知模型'),'tokens':number(row.get('totalTokens')),
                          'share':min(1,weight(row)/scale)},**({'credits':number(row.get('credits'))} if number(row.get('credits')) else {}),
                         **({'priceNote':price_note(row)} if price_note(row) else {}))
                    for row in sorted(models,key=weight,reverse=True)[:3]]
        points={int(row.get('timestamp',0)):number(row.get('totalTokens')) for row in usage.get('hours',[])} if short else {str(row.get('date',''))[:10]:number(row.get('totalTokens')) for row in usage.get('days',[])}
        history=[points.get(slot,0) for slot in slots]
        inputs=number(summary.get('cacheEligibleInputTokens',summary.get('inputTokens')));cache=number(summary.get('cacheReadInputTokens') or summary.get('cachedInputTokens'))
        cost=summary_cost_value(summary)
        if cost is not None:cost=number(cost)
        requests=int(number(summary.get('requests')));unpriced=int(number(summary.get('unpricedRequests')))
        if requests and unpriced>=requests:cost=None
        if not available:status=str(usage.get('error') or ('待同步' if not bundle else '暂不可用'))
        elif usage.get('refreshError'):status='刷新失败 · 保留原数据'
        elif usage.get('localError'):status='本机记录未读取'
        elif usage.get('partial'):status='部分记录未读取'
        elif unpriced>=requests and requests and not credits:status='费用待定价'
        return {'id':pid,'name':label,**module_icon(pid),'subtitle':subtitle,'status':status,'available':available,'credits':credits or None,'clients':client_rows(usage.get('clients')) or None,
                'cost':cost,'tokens':total,'requests':requests,'output':number(summary.get('outputTokens')),
                'cache':min(1,cache/inputs) if inputs else None,'cacheInputs':inputs,'coverage':number(summary.get('coverageRatio')) if summary.get('coverageRatio') is not None else None,
                'sessions':int(number(summary.get('sessions'))),'unpriced':unpriced,'models':model_rows,'history':history,
                # Some requests unpriced: the cost covers only the rest, which the card says beside it. All unpriced
                # already reads 费用待定价; OpenCodex shows its 已定价 share instead.
                'priceNote':'%d 次未定价'%unpriced if 0<unpriced<requests and not credits and pid!='opencodex' else None}
    providers=[]
    for source,label,usage in selected:
        status='运行正常' if source=='opencodex' and data.get('healthz') else '已同步'
        providers.append(provider(source,label,usage,'',status))
        # A service in trouble right now, from its official status page (服务状态 on).
        if view_settings()['serviceStatus']:
            note=service_status.note(data.get('service_status'),source)
            providers[-1]['serviceNote']=note
            # On its page, the same trouble as a row that says what is wrong and opens where to read about it.
            page=service_status.MODULE_PAGES.get(source);state=((data.get('service_status') or {}).get(page or '')) if note else None
            providers[-1]['serviceStatus']={'name':service_status.PAGES[page][0],'note':note,'detail':service_status.trouble(state),
                                            'link':service_status.PAGES[page][2]} if state else None
    # The client's card still shows all its own records, while Summary adds what summary_usage counts.
    counting=summary_usage(selected)
    for p,(source,label,usage) in zip(providers,selected):
        part=counting[source];carried=part['carried']
        if part.get('proxy'):
            p['summaryIncluded']=False;p['subtitle']='未计入 Summary'
        elif part['usage'] is None:
            p['summaryIncluded']=False;p['subtitle']='已由 %s 计入'%'、'.join(carried)
        else:
            p['summaryIncluded']=True
            if carried:
                part=provider(source,label,part['counted'],'','已同步')
                p['counted']={key:part[key] for key in ('cost','tokens','output','requests','unpriced','cache','cacheInputs','history')}
                p['subtitle']='%d 次已由 %s 计入'%(sum(carried.values()),'、'.join(carried))
    # Google's Gemini desktop app keeps no token counts here: with it installed, Gemini's card says its figures leave it out.
    if app_info('Gemini').get('CFBundleIdentifier')=='com.google.GeminiMacOS':
        for p in providers:
            if p['id']=='gemini':p['subtitle']=(p['subtitle']+' · ' if p['subtitle'] else '')+'不含 Gemini App 用量'
    def summary_history(p):return (p.get('counted') or p)['history']
    def first_activity(p):
        usage=bundle.get(p['id'],{})
        return (usage.get('counted') if p.get('counted') else usage).get('firstActivityAt')
    # Summary's chart draws what each source counts, so both series are rebucketed alike.
    histories=providers+[p['counted'] for p in providers if p.get('counted')]
    # Crop only today's chart, never the statistics window. Preserve a short zero
    # lead-in before the earliest source activity, and use actual time spacing.
    chart_positions=None;chart_partial=None
    if key=='today' and slots:
        active=[i for i in range(len(slots)) if any(summary_history(p)[i]>0 for p in providers if p['summaryIncluded'])]
        if active:
            first_index=active[0]
            activity=[number(t) for t in (first_activity(p) for p in providers if p['summaryIncluded']) if t is not None and start<=number(t)<=end]
            first_call=min(activity) if activity else max(start,slots[first_index])
            first_call=min(first_call,end-0.001)
            padding=min(300,max(30,(end-first_call)*0.06))
            chart_start=max(start,first_call-padding)
            # A midnight request still receives a tiny visual zero lead-in.
            chart_times=[chart_start,first_call];groups=[]
            for index in range(first_index,len(slots)):
                stamp=min(slots[index]+3600,end)
                if len(chart_times)>2 and stamp<=chart_times[-1]:groups[-1].append(index)
                else:chart_times.append(stamp);groups.append([index])
            duration=max(0.001,end-chart_start)
            chart_positions=[(stamp-chart_start)/duration for stamp in chart_times]
            if chart_positions[1]<0.01:
                chart_positions=[0,0.04]+[0.04+0.96*x for x in chart_positions[2:]]
            for h in histories:h['history']=[0,0]+[sum(h['history'][i] for i in group) for group in groups]
            # The last point is the hour still under way: how far into it, for the chart to draw it at its pace so far.
            # Take the last group's first slot so exact top-of-hour merges stay full hours, and clamp to start (R10-3).
            first=slots[groups[-1][0]]
            if first+3600>end:chart_partial=max(0,math.floor(end-max(first,start)))
            labels=[datetime.fromtimestamp(stamp,now.tzinfo).strftime('%H:%M') for stamp in chart_times]
            span=datetime.fromtimestamp(chart_start,now.tzinfo).strftime('%m/%d %H:%M')+'–'+datetime.fromtimestamp(end,now.tzinfo).strftime('%H:%M')
    # Keep long histories legible without dropping recorded totals from the cards.
    unit='每小时' if short else '每天'
    if len(slots)>60:
        size=int((len(slots)+59)//60)
        for h in histories:h['history']=[sum(h['history'][i:i+size]) for i in range(0,len(slots),size)]
        labels=[labels[i] for i in range(0,len(slots),size)];unit='每 %d 天'%size
    chart_status=('数据暂不可用' if refresh_failed(data.get('range_usage_error')) else '待同步') if not bundle else ('部分图表数据不可用' if any(p.get('error') or p.get('chartUnavailable') for p in usage_sources) else '')
    if any(p.get('historyTruncated') or p.get('entriesTruncated') for p in usage_sources):chart_status='仅含现有记录'
    # The figures reach back further than the chart: a source that kept fewer days than it counted, or records older
    # than the 366 days drawn (a local source keeps every day, so its sums always matched and the note never showed).
    try:clipped=(datetime.strptime(period[-1][:10],'%Y-%m-%d')-datetime.strptime(period[0][:10],'%Y-%m-%d')).days>365
    except (IndexError,ValueError):clipped=False
    if key=='all' and (clipped or any(number(p.get('summary',{}).get('requests'))>sum(number(day.get('requests')) for day in p.get('days',[])) for p in usage_sources)):chart_status='图表展示最近 366 天'
    # The Summary adds every shown source, so its time is the oldest of their last good reads.
    reads=[r for r in (u.get('readAt') or bundle.get('_fetchedAt') for u in usage_sources if u.get('summary')) if r]
    updated=''
    if reads:
        read=datetime.fromtimestamp(min(reads),now.tzinfo)
        updated='更新时间：'+read.strftime('%H:%M' if read.date()==now.date() else '%m/%d %H:%M')
    # A phone's own grouping (在手机上看) for this reading, else the computer's.
    grouping=data.get('displayed_group') or view_settings()['groupBy']
    if grouping not in GROUPINGS:grouping='tool'
    cards=(model_cards(selected,counting) if grouping=='model' else project_cards(selected) if grouping=='project' else None) if bundle else None
    return {'date':now.date().isoformat(),'dates':labels,'providers':providers,'rangeKey':key,'rangeLabel':RANGES[key],
            'grouping':grouping,'groupings':[{'key':k,'label':v} for k,v in GROUPINGS.items()],'cards':cards,'currency':currency_unit(data),
            'groupNote':None,
            'chartUnit':unit,'chartSpan':span,'period':period,'chartStatus':chart_status,'updated':updated,'fetchedAt':bundle.get('_fetchedAt'),'chartPositions':chart_positions,'chartPartial':chart_partial,
            'heatmap':heatmap_payload(bundle,key,now,selected,data.get('range_usage_error'),start,end) if module_enabled('heatmap') and selected else None,
            'showSummary':module_enabled('summary'),'allowCollapse':view_settings()['allowCollapse'],'expandedProviders':view_settings()['expandedProviders']}



def native_menu_line(line):
    # System semantic colors preserve contrast in both appearances and when selected.
    label,separator,raw=line.partition(' | ')
    if not separator:return line
    options=dict(part.split('=',1) for part in shlex.split(raw) if '=' in part)
    for key in ('color','sfcolor','sfcolors','panelattention','paneldetail','panelfallback','panelgauges','panelsection','panelstatus','panelradio','panelusagelevel','panelkey','paneltool','paneleffort','panelshare','panelsharelevel'):options.pop(key,None)
    return label+separator+' '.join(as_option(k,v) for k,v in options.items())


def home_order_row(settings):
    """主页顺序: how to change it (drag a row on the homepage, or ⌥↑ ⌥↓), and the way back once it is changed."""
    custom=bool(settings.get('homeOrder'))
    children=[{'label':'在主页按住一行，拖到想要的位置；键盘选中一行后按 ⌥↑ 或 ⌥↓。订阅、API 和其他各自排序，工具卡片按用量排','children':[]}]
    if custom:children+=[{'label':'','separator':True,'children':[]},
                         {'label':'恢复默认顺序','symbol':'arrow.counterclockwise','action':['reset-module-order'],'children':[]}]
    return {'label':'主页顺序','symbol':'arrow.up.arrow.down','value':'自定义' if custom else '默认','children':children}


def resource_panel_entries(data):
    entries=panel_entries(management_lines(data))
    services={service.label:service for service in catalog.SERVICES}
    loaders=external_loaders()
    groups={label:[] for label in ('订阅','API','其他')}
    for entry in entries:
        if entry.get('separator'):continue
        label=entry['label'];service=services.get(label)
        source=service.key if service else ('komari' if label.startswith('Komari 监控') else 'updates' if label=='工具更新'
            else 'sessions' if label=='会话' else 'opencodex' if label.startswith('OpenCodex 管理') else None)
        if entry.get('children') and resource_cache_names(source,loaders):
            entry['onOpenAction']=['refresh-source',source]
        # Refresh sits beside Summary; SwiftBar's own submenu covers its housekeeping.
        if label=='刷新数据':continue
        # The module a row is, so the panel can drag it to another place in its group.
        if source:entry['module']=source
        groups[service.category if service else '其他'].append(entry)
    # Each group in the order the user dragged its rows into (a row that is no module, Starmeter's, stays last).
    order=preferences.home_order(view_settings())
    for items in groups.values():
        items.sort(key=lambda e:order.index(e['module']) if e.get('module') in order else len(order)+1)
    # Groups are separated by a line; their names are obvious from the rows themselves.
    result=[]
    for items in groups.values():
        if items:result.extend(([{'label':'','separator':True,'children':[]}] if result else [])+items)
    return result


def presentation_settings():
    """The display preferences the panel applies at once. The homepage order is the one in effect, every module in it:
    after 恢复默认顺序 that is the default order itself, so the panel puts it back without waiting for the next snapshot
    (ORDER-3)."""
    settings=view_settings()
    out={key:settings[key] for key in ('revision','visible','appearance','theme','allowCollapse','expandedProviders')}
    out['homeOrder']=preferences.home_order(settings)
    return out


def panel_snapshot(data,dashboard=None,options=None):
    dashboard=dashboard if dashboard is not None else dashboard_payload(data)
    if MAC_APP:
        def without_new_bridge(entries):
            return [dict(entry,children=without_new_bridge(entry.get('children',[]))) for entry in entries
                    if entry.get('action')!=['set-claude-local','true']]
        options=without_new_bridge(options if options is not None else module_options(data))
    return {"schema":1,"project":{"name":PRODUCT,"url":REPOSITORY},"dashboard":dashboard,"menuBarText":menu_bar_value(data),"pinInterval":2,
            "entries":resource_panel_entries(data),"rangeOptions":range_options(dashboard['rangeKey']),
            "moduleOptions":options if options is not None else module_options(data),
            "appearance":view_settings()['appearance'],"theme":view_settings()['theme'],"preferences":presentation_settings(),
            "updateCount":update_attention_count(update_rows(data))}


def render(data):
    dashboard=dashboard_payload(data)
    options=module_options(data)
    native_rows=[item('主页模块…',sfimage='square.grid.2x2',**act('panel-modules'))]+detection_menu_lines()+about_menu_lines()
    if os.environ.get("OCX_NATIVE_LAYOUT") == "1" or not os.path.isdir(PANEL_APP):
        overview=[]
        if module_enabled('summary'):
            valid=[p for p in dashboard['providers'] if p['available'] and p.get('summaryIncluded',True)]
            total=sum((p.get('counted') or p)['tokens'] for p in valid)
            overview.append(item('Summary · '+dashboard['rangeLabel']+' · '+fmt_tokens(total)+' Token' if valid else 'Summary · 数据待同步'))
        for provider in dashboard['providers']:
            overview.append(item(provider['name']+' · '+(fmt_tokens(provider['tokens'])+' Token' if provider['available'] else provider['status'])))
        return "\n".join([title(data),'---']+[native_menu_line(line) for line in overview+(['---'] if overview else [])+management_lines(data)+['---']+module_menu_lines()])
    write_json_cache(cache_path("panel-view"),panel_snapshot(data,dashboard,options))
    return "\n".join([panel_title(title(data)),'---']+[native_menu_line(line) for line in native_rows])


# ---------------------------------------------------------------------------
# 动作
# ---------------------------------------------------------------------------
def applescript(source):
    return subprocess.run(["/usr/bin/osascript", "-e", source], capture_output=True, text=True)


def dialog_error(title,detail):
    if DESKTOP is not None:DESKTOP.error(title,detail)
    else:applescript('display alert '+as_literal(title)+' message '+as_literal(detail))


def choose_local_path(message,folder=False):
    if DESKTOP is not None:return DESKTOP.choose_path(message,folder)
    result=applescript('POSIX path of (choose '+('folder' if folder else 'file')+' with prompt '+as_literal(message)+')')
    return result.stdout.strip() if result.returncode==0 else None


def save_path(message,name):
    """Where to write a new file, suggested by name; None when the user cancels."""
    if DESKTOP is not None:return DESKTOP.save_path(message,name)
    result=applescript('POSIX path of (choose file name with prompt '+as_literal(message)+' default name '+as_literal(name)+' default location (path to desktop folder))')
    return result.stdout.strip() if result.returncode==0 else None


def export_usage(kind):
    """Write the range on screen as CSV (a row per day and tool) or JSON (totals, models and days per tool)."""
    if kind not in ('csv','json'):raise ValueError('invalid export')
    key=selected_range();bundle=read_cache(range_cache_name(key)).get('payload') or {}
    if bundle.get('range')!=key:
        dialog_error('还没有可导出的用量','“'+RANGES[key]+'”还在读取，读完后再导出。');return
    path=save_path('导出“%s”的用量'%RANGES[key],'starmeter-%s-%s.%s'%(key,usage_now().strftime('%Y%m%d'),kind))
    if not path:return
    selected=[(k,label,bundle.get(k) or {}) for k,label,_ in preferences.MODULES if k in preferences.USAGE and module_enabled(k)]
    counting=summary_usage(selected)
    text=usage_export.csv_text(selected,counting) if kind=='csv' else usage_export.json_text(selected,counting,key,RANGES[key],bundle.get('start'),bundle.get('end'),VERSION)
    # Excel opens a CSV with a byte-order mark as UTF-8, so tool names read correctly.
    with open(path,'w',encoding='utf-8-sig' if kind=='csv' else 'utf-8',newline='') as handle:handle.write(text)
    notify('已导出到 '+os.path.basename(path),subtitle='导出用量')


def open_local(path,text=False):
    if DESKTOP is not None:DESKTOP.open_local(str(path),text)
    else:subprocess.run(['/usr/bin/open']+(['-t'] if text else [])+[str(path)],check=True,timeout=5)


def save_overrides(values):
    if DESKTOP is not None:DESKTOP.save_overrides(values)
    else:connections.write_overrides(STATE_DIR,values)
    os.environ.update(values)


def as_literal(text):
    return '"' + str(text).replace("\\", "\\\\").replace('"', '\\"') + '"'


def as_expr(text):
    """AppleScript 里换行要写成 return 拼接。"""
    return " & return & ".join(as_literal(part) for part in str(text).split("\n"))


def confirm(message, detail="", accept="确定"):
    if DESKTOP is not None:return DESKTOP.confirm(message,detail,accept)
    body = message if not detail else message + "\n\n" + detail
    script = ("display dialog " + as_expr(body)
              + ' with title '+as_literal(PRODUCT)+' buttons {"取消", '+as_literal(accept)+'} default button "取消" with icon caution')
    result = applescript(script)
    return result.returncode == 0 and accept in (result.stdout or "")


def notify(message, subtitle=""):
    if DESKTOP is not None:
        DESKTOP.notice(subtitle,message);return
    script = "display notification " + as_literal(message) + ' with title ' + as_literal(PRODUCT)
    if subtitle:
        script += " subtitle " + as_literal(subtitle)
    applescript(script)


def terminal(command):
    """在独立终端标签执行；Apple Events 不可用时保留文件降级方式。"""
    try:
        result = subprocess.run(["/usr/bin/defaults", "read", "com.ameba.SwiftBar", "Terminal"],
                                capture_output=True, text=True, timeout=5)
        preferred = (result.stdout or "").strip()
    except Exception:
        preferred = ""
    return terminal_jobs.launch(command,preferred,STATE_DIR)


def ocx(args, timeout=240):
    binary = shutil.which("ocx") or "/opt/homebrew/bin/ocx"
    if not os.path.exists(binary):
        return "找不到 ocx 命令"
    try:
        result = subprocess.run([binary] + list(args), capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return "ocx " + " ".join(args) + " 执行超时"
    if result.returncode != 0:
        output = (result.stdout or "") + (result.stderr or "")
        lines = [line for line in output.strip().splitlines() if line.strip()]
        return shorten(lines[-1], 160) if lines else "命令执行失败"
    return None


def cli_action(args, ok_message):
    error = ocx(args)
    label = "ocx " + " ".join(args)
    if error:
        notify("失败：" + error, subtitle=label)
    else:
        notify(ok_message, subtitle=label)


def api_action(path, method, body, ok_message, fail_prefix="操作失败"):
    _, error = request(path, method=method, body=body, timeout=30.0)
    if error:
        notify("%s：%s" % (fail_prefix, error[1] or error[0]), subtitle=path)
    else:
        invalidate_caches(list(OPENCODEX_ENDPOINTS))
        notify(ok_message, subtitle=path)


def invalidate_caches(names):
    for name in names:
        record = read_cache(name)
        record["force"] = True
        record["retryAt"] = 0
        record["schema"] = 1
        write_json_cache(cache_path(name), record)


def run_action(name, extra):
    if name in ("panel", "panel-modules"):
        write_json_cache(cache_path("panel-open"), {"schema":1,"mode":"modules" if name=="panel-modules" else "home","createdAt":time.time()})
        if os.path.isdir(PANEL_APP):
            # Not "-g": the panel opens active, so its glass and controls don't change look on the first click.
            subprocess.run(["/usr/bin/open", "-a", PANEL_APP, "--args",
                            "--plugin", os.path.abspath(PLUGIN), "--snapshot", cache_path("panel-view"),
                            "--state-dir", STATE_DIR],
                           capture_output=True, timeout=5)
    elif name in ('set-module','set-appearance','set-theme','reset-modules'):
        if name=='set-module':preferences.update(STATE_DIR,'module',extra[0] if extra else '',extra[1] if len(extra)>1 else '')
        elif name=='set-appearance':preferences.update(STATE_DIR,'appearance',extra[0] if extra else '')
        elif name=='set-theme':preferences.update(STATE_DIR,'theme',extra[0] if extra else '')
        else:preferences.update(STATE_DIR,'reset')
        if name=='set-module' and len(extra)==2 and extra[1]=='true' and extra[0] in RESOURCE_CACHES:
            invalidate_caches(resource_cache_names(extra[0],external_loaders()))
        schedule_background_refresh()
    elif name == 'move-module':
        if len(extra)!=3 or extra[1] not in ('before','after'):raise ValueError('invalid homepage order')
        preferences.update(STATE_DIR,'move-'+extra[1],extra[0],extra[2])
    elif name == 'reset-module-order':
        preferences.update(STATE_DIR,'order-reset')
    elif name == 'set-subscription':
        if len(extra)!=2:raise ValueError('invalid subscription')
        preferences.update(STATE_DIR,'subscription',extra[0],extra[1])
    elif name == 'set-collapse':
        if len(extra)!=1:raise ValueError('invalid display action')
        preferences.update(STATE_DIR,'collapse',extra[0])
    elif name == 'set-auto-update':
        if len(extra)!=1:raise ValueError('invalid auto update setting')
        preferences.update(STATE_DIR,'auto-update',extra[0])
    elif name in ('set-usage-alert','set-reset-reminder'):
        if len(extra)!=1:raise ValueError('invalid alert setting')
        preferences.update(STATE_DIR,'usage-alert' if name=='set-usage-alert' else 'reset-reminder',extra[0])
    elif name == 'set-balance-alert':
        if len(extra)!=2:raise ValueError('invalid balance alert')
        set_balance_alert(*extra)
    elif name == 'set-subscription-price':
        if len(extra)!=1:raise ValueError('invalid subscription price')
        set_subscription_price(extra[0])
    elif name == 'set-expanded':
        if len(extra)!=2:raise ValueError('invalid expansion action')
        preferences.update(STATE_DIR,'expanded',extra[0],extra[1])
    elif name == 'detect-modules':
        # Only what is new is added: what is ticked stays ticked, what was taken off stays off unless found.
        detected=detected_modules();current=set(view_settings()['visible']);labels={k:label for k,label,_ in preferences.MODULES}
        added=[k for k in detected if k not in current and k in labels]
        invalidate_caches([detection_cache_name()])
        if not added:dialog_error('没有新找到的模块','这台电脑上能找到的都已经在主页上了。')
        elif confirm('加到主页：'+'、'.join(labels[k] for k in added),'只加不减：已勾选的模块保持不变。只检查本机目录与已有配置，不读取对话正文，不显示 Key。',accept='加到主页'):
            for key in added:preferences.update(STATE_DIR,'module',key,'true')
            schedule_background_refresh()
    elif name == 'detect-source':
        # One tool looked for again at once, not from the last five minutes' answer: found, it goes on the homepage;
        # either way the page says what it found.
        labels={k:label for k,label,_ in preferences.MODULES}
        if len(extra)!=1 or extra[0] not in labels:raise ValueError('invalid source')
        key=extra[0];invalidate_caches([detection_cache_name()])
        found=key in detected_modules();shown=key in view_settings()['visible']
        if found and not shown:preferences.update(STATE_DIR,'module',key,'true')
        # The answer shows on the row itself (look_again), where it was asked.
        checks=read_cache('source-checks');checks['schema']=1
        checks[key]={'found':found,'added':found and not shown,'checkedAt':time.time()}
        write_json_cache(cache_path('source-checks'),checks)
        schedule_background_refresh()
    elif name == 'refresh-view':
        schedule_background_refresh()
    elif name == 'refresh-source':
        refresh_resource(extra[0] if len(extra)==1 else '')
    elif name == 'refresh-now':
        refresh_now(extra[0] if len(extra)==1 else '')
    elif name in ('choose-client-home','reset-client-connection','reveal-client-home','set-proxy-address','choose-admin-token'):
        configure_client_action(name,extra)
    elif name in ('configure-connection','clear-connection'):
        configure_connection(extra[0] if len(extra)==1 else '',name=='clear-connection')
    elif name == 'add-api-key':
        add_api_key(extra[0] if len(extra)==1 else '')
    elif name in ('rename-api-key','remove-api-key'):
        if len(extra)!=2:raise ValueError('invalid key action')
        (rename_api_key if name=='rename-api-key' else remove_api_key)(*extra)
    elif name == 'test-api-key':
        if not 1<=len(extra)<=2:raise ValueError('invalid key check')
        test_api_key(*extra)
    elif name == 'auto-source':
        preferences.update(STATE_DIR,'auto-path',extra[0] if len(extra)==1 else '')
        schedule_background_refresh()
    elif name == 'open-settings':
        path=DESKTOP.config_file() if DESKTOP is not None else connections.ensure_file(STATE_DIR)
        open_local(path,text=True)
    elif name == 'open-claude':
        if extra:raise ValueError('invalid app action')
        if DESKTOP is not None:
            DESKTOP.open_claude();return 0
        subprocess.run(['/usr/bin/open','-a','Claude'],check=True,timeout=5)
    elif name in ('set-claude-oauth','reauthorize-claude-oauth'):
        reauthorize=name=='reauthorize-claude-oauth'
        if reauthorize and extra:raise ValueError('invalid Claude authorization action')
        value='true' if reauthorize else extra[0] if len(extra)==1 else ''
        if value not in ('true','false'):raise ValueError('invalid Claude OAuth preference')
        if value=='true':
            if reauthorize or not view_settings()['claudeOAuthUsage']:
                title='重新读取 Claude Code 登录？' if reauthorize else '使用 Claude Code 登录查询用量？'
                detail='读取 Claude Code 现有登录，仅向 api.anthropic.com 查询订阅用量。无需 Cookie 或模型调用。登录过期时可启动 Code 自检续期，不发送消息。\n凭据只在内存；不写入插件配置或日志。macOS 可能询问钥匙串权限。'
                # By the system, as the engine says it: on macOS the login is in the keychain and renewed through Code.
                if sys.platform != 'darwin':
                    detail='读取 Claude Code 本机登录文件，仅向 api.anthropic.com 查询用量。不会读取 Cookie，也不会调用模型。凭据不写入插件配置或日志；登录过期时在 Claude Code 重新登录。'
                if not confirm(title,detail,accept='重新读取' if reauthorize else '启用'):return
            preferences.update(STATE_DIR,'claude-oauth','true')
            # Renewal can take half a minute, so the background worker does it, as a retry.
            write_json_cache(cache_path('claude-retry'),{'schema':1,'requestedAt':time.time()})
        else:
            preferences.update(STATE_DIR,'claude-oauth','false');claude_oauth.clear(STATE_DIR)
        invalidate_caches(['claude_subscription'])
        if value=='true':launch_background('--background-refresh-wait')
        else:schedule_background_refresh()
    elif name == 'set-cursor-usage':
        value=extra[0] if len(extra)==1 else ''
        if value not in ('true','false'):raise ValueError('invalid Cursor usage preference')
        if value=='true' and not view_settings()['cursorUsage']:
            if not confirm('读取 Grok Build 用量记录？','Grok Build 不在本机记录 Token。开启后，插件读取 Grok Build 桌面版或 Cursor CLI 已保存的登录，只用它向 cursor.com 查询本账户的用量记录（模型、Token 与费用），桌面版和 CLI 的用量都包括在内。\n令牌只在内存中使用，不保存、不刷新、不改写，也不发往其他地址。',accept='开启'):return
        preferences.update(STATE_DIR,'cursor-usage',value)
        if value=='true':preferences.update(STATE_DIR,'module','cursor','true')
        else:
            # No cache folder yet (nothing read so far): nothing to clear.
            try:cached=os.listdir(CACHE_DIR)
            except OSError:cached=[]
            for name in [n for n in cached if n.startswith(('cursor_usage_','cursor_subscription'))]:
                try:os.unlink(os.path.join(CACHE_DIR,name))
                except OSError:pass
        invalidate_caches([range_cache_name(),'cursor_subscription'])
        schedule_background_refresh()
    elif name == 'set-cursor-keychain':
        # The user's click is the consent, macOS's own question the authorisation; turned on, Cursor is read at once.
        value=extra[0] if len(extra)==1 else ''
        if value not in ('true','false'):raise ValueError('invalid Cursor keychain setting')
        preferences.update(STATE_DIR,'cursor-keychain',value)
        # The Cursor card's events and the plan read again with the new choice, not held by the last failure's backoff.
        invalidate_caches([range_cache_name(),'cursor_usage_events','cursor_subscription'])
        if value=='true' and view_settings()['cursorUsage']:
            if module_enabled('cursor-subscription'):
                try:refresh_now('cursor-subscription')
                except ValueError:pass
            # The Cursor card alone (its switch is on its page too): its records are asked for now, so macOS asks about
            # the keychain at once; the range is counted again from them in the background.
            if module_enabled('cursor'):
                moment=usage_now();start,end=range_bounds(selected_range(),moment)
                cursor_range_usage(start,end,moment)
        schedule_background_refresh()
    elif name == 'set-keep-usage':
        value=extra[0] if len(extra)==1 else ''
        if value not in ('true','false'):raise ValueError('invalid keep usage setting')
        if value=='false' and view_settings()['keepCleanedUsage']:
            if not confirm('不再保留已清理记录的用量？','Claude Code 等工具会删掉旧记录（Claude Code 默认保留 30 天）。关闭后删除已保留的用量，“全部”和更早的日子只按还在的记录统计，删除后无法恢复。',accept='关闭并删除'):return
            usage_archive_store.clear(STATE_DIR)
        preferences.update(STATE_DIR,'keep-usage',value)
        schedule_background_refresh()
    elif name == 'retry-claude-usage':
        if extra or not view_settings()['claudeOAuthUsage']:raise ValueError('invalid Claude refresh action')
        now=time.time()
        if 0<=now-claude_retry_pending()<5:return
        write_json_cache(cache_path('claude-retry'),{'schema':1,'requestedAt':now})
        invalidate_caches(['claude_subscription'])
        launch_background('--background-refresh-wait')
    elif name == 'set-claude-live':
        value=extra[0] if len(extra)==1 else ''
        if value not in ('true','false'):raise ValueError('invalid Claude usage preference')
        if value=='true' and not view_settings()['claudeLiveUsage']:
            detail='仅在点击“在线查询一次”时读取 Claude App 的钥匙串和 Cookie，向 https://claude.ai 查询订阅用量。平时只读取本机快照，不自动请求。\n凭据只在内存，不写入配置、日志或 GitHub；不查询余额，不调用模型。'
            if not confirm('允许手动查询 Claude 用量？',detail,accept='允许读取'):return
        preferences.update(STATE_DIR,'claude-live',value)
        if value=='false':invalidate_caches(['claude_subscription_manual'])
        invalidate_caches(['claude_subscription']);schedule_background_refresh()
    elif name == 'set-claude-local':
        value=extra[0] if len(extra)==1 else ''
        if MAC_APP and value=='true':raise ValueError('standalone status-line setup unavailable')
        if value not in ('true','false'):raise ValueError('invalid local Claude setting')
        if value=='true':
            if not confirm('启用本机用量回传？','在 '+str(claude_local.settings_path())+' 中连接官方状态栏回调。只保存订阅百分比、重置时间和更新时间，不读取 Cookie 或对话内容。已有状态栏会备份并继续执行，关闭时恢复。\n需等待 Claude Code 产生响应后才会有新数据。',accept='启用'):return
            claude_local.install(STATE_DIR)
        else:claude_local.uninstall(STATE_DIR)
        invalidate_caches(['claude_subscription']);schedule_background_refresh()
    elif name == 'refresh-claude-online':
        if extra:raise ValueError('invalid Claude query')
        if not view_settings()['claudeLiveUsage']:
            run_action('set-claude-live',['true'])
            if not view_settings()['claudeLiveUsage']:return
        payload,error=claude_live.live_subscription(source_path('claude'),consent=True)
        if error:
            applescript('display alert "Claude 在线查询未完成" message '+as_literal(error[1]));return
        write_json_cache(cache_path('claude_subscription_manual'),{'schema':1,'payload':payload,'root':source_path('claude')})
        invalidate_caches(['claude_subscription']);schedule_background_refresh()
    elif name == 'update-cli':
        key=extra[0] if len(extra)==1 else ''
        product=update_channels.product(key)
        if not product or product['kind']!='cli' or key not in selected_update_ids() or not module_enabled('updates'):raise ValueError('invalid update target')
        binary=product_binary(product)
        if not binary:raise ValueError('CLI not installed')
        # The command its channel calls for: brew upgrade, npm install -g, or the CLI's own update.
        run=update_channels.update_plan(key,binary,update_channels.cli_channel(key,binary))
        if not run:
            dialog_error('这个安装方式没有更新命令','请到官网下载新版本，或用安装它的工具更新。');return
        if DESKTOP is not None:
            DESKTOP.update_cli(binary,key,run);return 0
        if run==[binary,'update']:
            helptext=subprocess.run([binary,'--help'],capture_output=True,text=True,check=True,timeout=5).stdout
            if not re.search(r'^\s+update(?:\s|\|)',helptext,re.M):
                dialog_error('当前版本不支持 update 命令','请通过官方安装方式更新。');return
        refresh_url=None if MAC_APP else 'swiftbar://refreshplugin?name='+urllib.parse.quote(SWIFTBAR_NAME)
        terminal(terminal_jobs.update_command(binary,key,STATE_DIR,refresh_url,run))
    elif name == 'open-cli-update-log':
        if extra or not module_enabled('updates'):raise ValueError('invalid update log action')
        path=terminal_jobs.latest_log(STATE_DIR,selected_update_ids())
        if path:open_local(path,text=True)
    elif name == 'reveal-source':
        key=extra[0] if len(extra)==1 else ''
        if key not in preferences.USAGE:raise ValueError('invalid source')
        locations=[p for p in source_locations(key) if os.path.exists(p)]
        if locations:open_local(locations[0] if os.path.isdir(locations[0]) else os.path.dirname(locations[0]))
    elif name == 'choose-source':
        key=extra[0] if extra else ''
        if key not in preferences.USAGE:raise ValueError('invalid source')
        prompt='选择 Claude App 数据目录（包含 claude-code-sessions 或 plan-usage-history.json）' if key=='claude' else '选择 '+key+' 的用量记录目录'
        chosen=choose_local_path(prompt,folder=True)
        if chosen:
            preferences.update(STATE_DIR,'path',key,chosen);schedule_background_refresh()
    elif name == "export-usage":
        if len(extra)!=1:raise ValueError('invalid export')
        export_usage(extra[0])
    elif name == "set-currency":
        if len(extra)!=1:raise ValueError('invalid currency')
        preferences.update(STATE_DIR,'currency',extra[0])
        if extra[0]=='CNY':schedule_background_refresh()
    elif name == "set-cny-rate":
        if extra:raise ValueError('invalid exchange rate')
        rate=view_settings()['cnyRate']
        answer=text_dialog('1 美元合多少人民币？留空则每天按欧洲央行参考汇率自动更新。','%g'%rate if rate else '',title='汇率')
        if answer is None:return
        try:preferences.update(STATE_DIR,'cny-rate',answer.strip().lstrip('¥'))
        except ValueError:dialog_error('汇率无效','请填写 1 到 20 之间的数字，或留空自动更新。');return
        schedule_background_refresh()
    elif name == "set-service-status":
        if len(extra)!=1:raise ValueError('invalid service status setting')
        preferences.update(STATE_DIR,'service-status',extra[0])
        if extra[0]=='false':invalidate_caches(['service_status'])
        else:schedule_background_refresh()
    elif name == "set-session-alerts":
        if len(extra)!=1:raise ValueError('invalid session alert setting')
        preferences.update(STATE_DIR,'session-alerts',extra[0])
    elif name == "refresh-live":
        if extra:raise ValueError('invalid live refresh')
        refresh_live()
    elif name == "prefetch-ranges":
        # The range menu opened: the engine reads its ranges ahead; this reference has no background reader for it.
        if extra:raise ValueError('invalid prefetch')
    elif name == "set-pin-interval":
        if len(extra)!=1:raise ValueError('invalid pin interval')
        preferences.update(STATE_DIR,'pin-interval',extra[0])
    elif name == "set-menu-bar":
        key=extra[0] if len(extra)==1 else ''
        if key not in preferences.MENU_BAR:raise ValueError('invalid menu bar value')
        preferences.update(STATE_DIR,'menu-bar',key)
        if key=='cost':schedule_background_refresh()
    elif name == "set-group":
        key=extra[0] if len(extra)==1 else ''
        if key not in GROUPINGS:raise ValueError('invalid grouping')
        preferences.update(STATE_DIR,'group',key)
    elif name == "set-range":
        key=extra[0] if extra else "today"
        if key not in RANGES:raise ValueError("invalid range")
        if DESKTOP is not None:DESKTOP.save_range(key)
        else:write_json_cache(cache_path("view-range"),{"schema":1,"range":key})
        if DESKTOP is not None or cache_due(read_cache(range_cache_name(key)),refresh_ttl(60)):
            launch_background('--refresh-range')
    elif name == "refresh":
        invalidate_caches([range_cache_name()] + list(EXTERNAL_TTLS) + list(named_key_loaders()))
        schedule_background_refresh()
    elif name == "update-self":
        release=plugin_update({'self_update':read_cache('self_update').get('payload') or {}})
        if not release:notify('Starmeter 已是最新版本 '+VERSION);return 0
        if self_update_state().get('status')=='running':return 0
        if confirm('更新 Starmeter 到 '+release['latest']+'？','当前版本 '+VERSION+'。将从 GitHub 下载该版本的安装包，校验 SHA-256 后安装；原文件先备份，设置、Key 和统计记录都会保留。',accept='更新'):
            set_self_update_state(status='running',version=release['latest'])
            subprocess.Popen(['/bin/bash','-p',PLUGIN,'--self-update',release['latest']],stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL,start_new_session=True,close_fds=True)
    elif name == "check-app-updates":
        invalidate_caches(["app_updates", "badge", "self_update"])
        schedule_background_refresh()
    elif name == "refresh-monitor":
        invalidate_caches(["komari"])
        schedule_background_refresh()
    elif name == "restart":
        if confirm("重新启动 opencodex 代理？", "正在进行的请求会被中断，代理会自动恢复到就绪状态。"):
            cli_action(["restart"], "代理已重新启动")
    elif name == "stop":
        if confirm("停止 opencodex 代理？",
                   "代理会停止，并同时把 ChatGPT 编程客户端还原为原生配置。\n需要时点「启动代理」可以重新开启。"):
            cli_action(["stop"], "代理已停止")
    elif name == "start":
        notify("正在启动 opencodex…")
        error = ocx(["ensure"]) or ocx(["start"])
        notify("启动失败：" + error if error else "代理已启动")
    elif name == "sync":
        notify("正在同步模型到 ChatGPT…")
        api_action("/api/sync", "POST", {}, "模型已同步到 ChatGPT")
    elif name == "repair":
        if confirm("修复自启动服务？", "会重新注册后台服务，可能需要输入管理员密码。"):
            cli_action(["service", "repair"], "自启动服务已修复")
    elif name == "status":
        terminal("ocx status")
    elif name == "update":
        tag = extra[0] if extra else "latest"
        if confirm("更新 opencodex（通道 " + tag + "）？", "更新需要几分钟，完成后会自动重启代理。"):
            _, error = request("/api/update/run", method="POST",
                               body={"tag": tag, "restart": True}, timeout=30.0)
            try:
                os.unlink(UPDATE_STATUS_CACHE)
            except OSError:
                pass
            detail = str((error or (None, "", None))[1] or "")
            if error and "already_latest" in detail:
                notify("已是最新版本", subtitle="OpenCodex 无需更新")
            elif error:
                notify("操作失败：" + str(error[1] or error[0]), subtitle="/api/update/run")
            else:
                notify("更新任务已启动", subtitle="/api/update/run")
    elif name == "check-update":
        payload, error = request("/api/update/check", timeout=30.0)
        if error:
            notify("检查更新失败：" + str(error[1] or error[0]))
        else:
            write_json_cache(UPDATE_STATUS_CACHE, {"schema": 1, "payload": payload, "fetchedAt": time.time()})
            if (payload or {}).get("updateAvailable"):
                notify("发现新版本 " + str(payload.get("latestVersion")),
                       subtitle="当前 " + str(payload.get("currentVersion")))
            else:
                notify("已是最新版本 " + str((payload or {}).get("currentVersion") or ""))
    elif name == "account-use":
        account_id = extra[0] if extra else ""
        if confirm("切换到账号 " + account_id + "？", "之后的请求会使用这个账号。"):
            api_action("/api/codex-auth/active", "PUT", {"accountId": account_id},
                       "已切换激活账号", "切换失败")
    elif name == "account-pause":
        account_id = extra[0] if extra else ""
        paused = (extra[1] if len(extra) > 1 else "true") == "true"
        api_action("/api/codex-auth/accounts/pause", "PUT", {"id": account_id, "paused": paused},
                   "账号已暂停" if paused else "账号已启用", "操作失败")
    elif name == "pool-strategy":
        strategy = extra[0] if extra else ""
        labels = {"quota": "按额度", "round-robin": "轮询", "fill-first": "用完再换"}
        api_action("/api/codex-auth/pool-strategy", "PUT", {"strategy": strategy},
                   "调度策略已改为「%s」" % labels.get(strategy, strategy), "切换失败")
    elif name == "auto-switch":
        threshold = extra[0] if extra else ""
        api_action("/api/codex-auth/auto-switch", "PUT", {"threshold": int(threshold or 80)},
                   "额度超过 %s%% 时自动切换账号" % threshold, "设置失败")
    elif name == "failover":
        threshold = extra[0] if extra else ""
        api_action("/api/codex-auth/failover", "PUT", {"threshold": int(threshold or 1)},
                   "失败换账号阈值已设为 " + (threshold if threshold != "0" else "不自动换"), "设置失败")
    elif name == "copy-url":
        if DESKTOP is not None:DESKTOP.copy(BASE)
        else:subprocess.run(["/usr/bin/pbcopy"], input=BASE.encode("utf-8"))
        notify("已复制管理地址")
    elif name == "copy-token":
        token = admin_token()
        if token:
            if DESKTOP is not None:DESKTOP.copy(token)
            else:subprocess.run(["/usr/bin/pbcopy"], input=token.encode("utf-8"))
            notify("已复制管理令牌")
        else:
            notify("没有找到管理令牌", subtitle=TOKEN_FILE)
    elif name == "open-home":
        open_local(OCX_HOME)
    elif name == "logs":
        if DESKTOP is not None:open_local(SERVICE_LOG,text=True);return 0
        terminal("tail -n 100 -f " + shlex.quote(SERVICE_LOG))
    return 0


def consume_panel_action():
    """SwiftBar executes panel actions through its existing plugin permissions."""
    pending = cache_path("panel-action")
    claimed = pending + ".processing-" + str(os.getpid())
    try:
        os.rename(pending, claimed)
    except OSError:
        return
    request_id = None
    action = None
    status = "rejected"
    reason = None
    try:
        with open(claimed, encoding="utf-8") as handle:
            record = json.load(handle)
        request_id = record.get("id")
        action = record.get("action")
        age = time.time() - float(record.get("createdAt", 0))
        if not isinstance(request_id, str) or len(request_id) > 64 or not isinstance(action, list):
            return
        if not action or not all(isinstance(value, str) for value in action) or not 0 <= age <= 60:
            return
        # Only an action already present in the rendered menu can be requested.
        snapshot=read_cache("panel-view")
        nodes = list(snapshot.get("entries") or [])+list(snapshot.get("rangeOptions") or [])+list(snapshot.get("moduleOptions") or [])
        # Header buttons beside Summary are always present, so their actions are always allowed.
        allowed = [["refresh-view"], ["refresh"], ["refresh-live"], ["detect-modules"], ["prefetch-ranges"]] + [["set-group", key] for key in GROUPINGS]
        dashboard=snapshot.get('dashboard') or {}
        if dashboard.get('allowCollapse'):
            allowed.extend([['set-expanded',p['id'],value] for p in dashboard.get('providers',[]) if p.get('id') in preferences.USAGE for value in ('true','false')])
        while nodes:
            node = nodes.pop()
            if node.get("onOpenAction"):
                allowed.append(node["onOpenAction"])
            if node.get("action"):
                allowed.append(node["action"])
                # A persistent picker may queue another click before the previous refresh.
                candidate=node['action']
                if len(candidate)==2 and candidate[0] in ('set-collapse','set-auto-update','set-reset-reminder','set-cursor-usage','set-cursor-keychain','set-keep-usage','set-session-alerts','set-service-status'):allowed.extend([[candidate[0],v] for v in ('true','false')])
                if len(candidate)==3 and candidate[0]=='set-module' and candidate[1] in preferences.KNOWN:
                    allowed.extend([['set-module',candidate[1],value] for value in ('true','false')])
            nodes.extend(node.get("children") or [])
        # A homepage row dragged before or after another: any two of the rows the panel shows.
        rows=[e['module'] for e in snapshot.get('entries') or [] if isinstance(e,dict) and e.get('module')]
        moved=len(action)==4 and action[0]=='move-module' and action[2] in ('before','after') and action[1] in rows and action[3] in rows
        if not moved and action not in allowed:
            return
        write_json_cache(cache_path("last-action"), {"action": action[0], "receivedAt": time.time()})
        run_action(action[0], action[1:])
        status = "done"
    except (OSError, ValueError, TypeError, AttributeError, RuntimeError, subprocess.SubprocessError) as exc:
        status = "failed"
        reason = "action-failed"
    finally:
        try:
            os.unlink(claimed)
        except OSError:
            pass
        if isinstance(request_id, str):
            write_json_cache(cache_path("panel-action-receipt"), {
                "schema": 1, "id": request_id, "status": status, "reason": reason, "finishedAt": time.time(),
                "preferences": presentation_settings() if status=="done" and action and action[0] in ("set-module","set-appearance","set-theme","reset-modules","set-collapse","set-expanded","detect-modules","move-module","reset-module-order") else None})


def main():
    global RENDER_MEMO
    sync_connection_cache()
    argv = sys.argv[1:]
    if argv and argv[0] == "--initialize-modules":
        if os.path.exists(os.path.join(STATE_DIR,'preferences.json')):
            print('保留已有模块选择');return 0
        detected=detected_modules()
        created=discovery.initialize(STATE_DIR,detected)
        print('已自动选择模块：'+', '.join(detected) if created else '保留已有模块选择')
        return 0
    if argv and argv[0] in ("--background-refresh","--background-refresh-wait"):
        return background_refresh(wait=argv[0]=="--background-refresh-wait")
    if argv and argv[0] == '--refresh-range':
        refresh_usage_range(wait=True)
        refresh_swiftbar()
        return 0
    if argv and argv[0] == "--self-update":
        return self_update_worker(argv[1] if len(argv) > 1 else "")
    if argv and argv[0] == "--action":
        action_name = argv[1] if len(argv) > 1 else ""
        write_json_cache(cache_path("last-action"), {"action": action_name, "receivedAt": time.time()})
        return run_action(action_name, argv[2:])
    if argv and argv[0] == "--refresh":
        return 0
    try:
        consume_panel_action()
        # Actions above may change settings; the render below sees one consistent snapshot.
        RENDER_MEMO = {}
        print(render(gather()))
    except Exception as exc:
        # A malformed response must never remove the menu or expose secrets in a traceback.
        print(title())
        print("---")
        print(item("数据读取异常 · " + type(exc).__name__))
        print(item("打开控制台", href=BASE + "/"))
        print(item("重新读取", **act("refresh")))
    finally:
        RENDER_MEMO = None
    return 0



if __name__ == "__main__":
    sys.exit(main())
