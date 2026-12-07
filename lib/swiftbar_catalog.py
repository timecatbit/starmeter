"""Display catalog. Membership, API configuration and usage are separate facts.

A portal capability is intentionally not a quota collector: its API key is only
sent for an explicit, read-only key check. Never infer a paid membership or
report a synthetic balance.
"""
from typing import NamedTuple

# Keep category identifiers stable while explaining what each group measures.
GROUP_LABELS = {'Harness': '工具 Token 用量', '订阅': '订阅用量', 'API': 'API'}

class Service(NamedTuple):
    key: str
    brand: str
    category: str
    url: str
    credential: str = ''
    capability: str = 'portal'

    @property
    def label(self):
        return self.brand + (' 订阅' if self.category == '订阅' else ' API')

SERVICES = (
    Service('chatgpt', 'ChatGPT', '订阅', 'https://chatgpt.com', capability='client'),
    Service('claude-subscription', 'Claude', '订阅', 'https://claude.ai/settings/usage', capability='desktop-usage'),
    Service('cursor-subscription', 'Grok Build', '订阅', 'https://cursor.com/dashboard', capability='account-usage'),
    Service('gemini-subscription', 'Gemini', '订阅', 'https://gemini.google.com', capability='antigravity'),
    Service('grok-subscription', 'Grok', '订阅', 'https://grok.com'),
    Service('kimi-subscription', 'Kimi', '订阅', 'https://www.kimi.com'),
    Service('minimax', 'MiniMax', '订阅', 'https://platform.minimax.io/user-center/payment/token-plan', 'MINIMAX_API_KEY', 'quota'),
    Service('qoder-subscription', 'Qoder', '订阅', 'https://qoder.cn/account/usage', capability='app-log'),
    Service('chatgpt-api', 'ChatGPT', 'API', 'https://platform.openai.com/usage', 'OPENAI_API_KEY'),
    Service('claude-api', 'Claude', 'API', 'https://platform.claude.com/usage', 'ANTHROPIC_API_KEY', 'cost'),
    Service('deepseek', 'DeepSeek', 'API', 'https://platform.deepseek.com/usage', 'DEEPSEEK_API_KEY', 'balance'),
    Service('gemini-api', 'Gemini', 'API', 'https://aistudio.google.com/usage', 'GEMINI_API_KEY'),
    Service('grok', 'Grok', 'API', 'https://console.x.ai', 'XAI_MANAGEMENT_API_KEY', 'balance'),
    Service('kimi-api', 'Kimi', 'API', 'https://platform.moonshot.cn/console/account', 'MOONSHOT_API_KEY', 'balance'),
    Service('minimax-api', 'MiniMax', 'API', 'https://platform.minimax.io/user-center/payment/balance', 'MINIMAX_PLATFORM_API_KEY'),
    Service('qoder-api', 'Qoder', 'API', 'https://qoder.cn/organizations', 'QODER_CN_API_KEY', 'balance'),
)
BY_KEY = {s.key: s for s in SERVICES}
MANUAL_SUBSCRIPTIONS = tuple(s.key for s in SERVICES if s.category == '订阅' and s.capability == 'portal')
PORTAL_APIS = tuple(s.key for s in SERVICES if s.category == 'API' and s.capability == 'portal')
BALANCE_APIS = tuple(s.key for s in SERVICES if s.category == 'API' and s.capability == 'balance')
# Each balance API's usual currency; Kimi's international site and some DeepSeek accounts report USD.
BALANCE_CURRENCIES = {'deepseek': 'CNY', 'grok': 'USD', 'kimi-api': 'CNY', 'qoder-api': 'Credits'}
CURRENCIES = ('CNY', 'USD', 'Credits')
# The Harness whose API-equivalent cost a subscription is weighed against, for how many times over it has paid off.
SUBSCRIPTION_USAGE = {'chatgpt': 'codex', 'claude-subscription': 'claude', 'cursor-subscription': 'cursor', 'gemini-subscription': 'gemini'}
# A key alone configures these; DeepSeek can also come from OpenCodex, Grok needs a Team ID and Qoder CN an organization ID.
KEY_ONLY_APIS = tuple(s.key for s in SERVICES if s.category == 'API' and s.key not in ('deepseek', 'grok', 'qoder-api'))
API_KEYS = {s.key: s.credential for s in SERVICES if s.credential}
# These aliases only identify API configuration; they never imply subscription.
KEY_ALIASES = {'gemini-api': ('GOOGLE_API_KEY',)}
# What a module shows once it is set up, said on its settings page until it is: some APIs only check the key.
SETUP_NOTES = {
    'minimax': '需要 MiniMax Token Plan 的 Key，显示套餐各窗口的用量',
    'chatgpt-api': 'OpenAI 没有余额接口：保存或测试时校验一次 Key，只表示 Key 可用',
    'claude-api': '管理员 Key 显示本月花费；个人 Key 只校验是否可用',
    'deepseek': '显示账户余额',
    'minimax-api': '保存或测试时校验一次 Key，只表示 Key 可用',
    'gemini-api': 'Google 没有余额接口：保存或测试时校验一次 Key，只表示 Key 可用',
    'grok': '需要 xAI 管理 Key 和 Team ID，显示团队余额',
    'kimi-api': '显示账户余额（国内站与国际站都可以）',
    'qoder-api': '仅团队版/企业版：组织管理员的 OpenAPI Key 和组织 ID，显示组织共享的加购 Credits；个人账号没有 API'}

def credential_names(key):
    primary = API_KEYS.get(key)
    return ((primary,) if primary else ()) + KEY_ALIASES.get(key, ())
