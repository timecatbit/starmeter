#!/usr/bin/env python3
"""The READMEs' star chart: the repository's GitHub stars over time, styled in Starmeter's midnight-blue starry
halftone theme (matching assets/starmeter.svg and the web/desktop stage), into stars.svg and stars-dark.svg.

The Star chart workflow (.github/workflows/stars.yml) runs it once a day and keeps the two pictures on the stars branch,
where the READMEs show them from: the chart never waits on another site (star-history.com's, shown before, sometimes
failed to load when its own GitHub quota ran out) and main's history stays free of daily commits.

    GITHUB_TOKEN=… python3 scripts/star_chart.py timecatbit/starmeter <folder>
"""
from datetime import datetime, timedelta, timezone
import json
import math
import os
from pathlib import Path
import sys
import urllib.request

THEMES = {
    False: {
        'bg': ('#F2F6FF', '#F8FAFF', '#FFFFFF'),
        'sheen': '#4F6DF5',
        'sheen_op': '0.10',
        'border': 'rgba(30, 58, 138, 0.12)',
        'star': '#3B5BDB',
        'star_max': 0.24,
        'title': '#0F172A',
        'soft': '#64748B',
        'rule': 'rgba(30, 58, 138, 0.10)',
        'line': ('#3B5BDB', '#4C6EF5', '#0EA5E9'),
        'area': ('#3B5BDB', '0.18', '#0EA5E9', '0.01'),
        'dot_ring': '#FFFFFF',
        'dot_fill': '#0EA5E9',
        'badge_bg': 'rgba(59, 91, 219, 0.08)',
        'badge_border': 'rgba(59, 91, 219, 0.16)',
        'badge_text': '#3B5BDB',
    },
    True: {
        'bg': ('#1A2F68', '#0C183E', '#050A24'),
        'sheen': '#7EA6F5',
        'sheen_op': '0.20',
        'border': 'rgba(196, 216, 255, 0.16)',
        'star': '#C4D8FF',
        'star_max': 0.42,
        'title': '#F8FAFC',
        'soft': 'rgba(196, 216, 255, 0.68)',
        'rule': 'rgba(196, 216, 255, 0.12)',
        'line': ('#7EA6F5', '#67E8F9', '#A5F3FC'),
        'area': ('#67E8F9', '0.24', '#1E3A8A', '0.01'),
        'dot_ring': '#08112E',
        'dot_fill': '#A5F3FC',
        'badge_bg': 'rgba(126, 166, 245, 0.14)',
        'badge_border': 'rgba(196, 216, 255, 0.22)',
        'badge_text': '#C4D8FF',
    },
}
WIDTH, HEIGHT = 800, 340
LEFT, RIGHT, TOP, BOTTOM = 66, 44, 102, 290
FACE = "-apple-system, BlinkMacSystemFont, 'SF Pro Display', 'Inter', 'Segoe UI', sans-serif"


def starred(repository, token):
    """When each star was given, oldest first (the API's star+json form carries the time)."""
    days, page = [], 1
    while True:
        request = urllib.request.Request(
            'https://api.github.com/repos/%s/stargazers?per_page=100&page=%d' % (repository, page),
            headers={'Accept': 'application/vnd.github.star+json', 'User-Agent': 'starmeter-star-chart',
                     **({'Authorization': 'Bearer ' + token} if token else {})})
        with urllib.request.urlopen(request, timeout=30) as answer:
            stars = json.load(answer)
        days += [datetime.fromisoformat(star['starred_at'].replace('Z', '+00:00')).date() for star in stars]
        if len(stars) < 100:
            return sorted(days)
        page += 1


def ceiling(count):
    """The axis's top and step: a round step, at least five stars high."""
    top = max(count, 5)
    step = 10 ** math.floor(math.log10(top))
    for each in (step / 5, step / 2, step, step * 2):
        if each >= 1 and top / each <= 5:
            step = each
            break
    return int(math.ceil(top / step) * step), int(step)


def sparkle_dots(cx, cy, span, fill, base_opacity):
    """A small 5x5 halftone four-point star matching Starmeter's logo."""
    step = span / 4
    out = []
    for row in range(5):
        for col in range(5):
            nx, ny = (col - 2) / 2, (row - 2) / 2
            edge = (abs(nx) ** 0.66 + abs(ny) ** 0.66) ** (1 / 0.66)
            bright = min(1.0, max(0.0, 1 - edge) ** 0.8 * 1.25 + 0.3 * math.exp(-(nx * nx + ny * ny) / 0.18))
            if bright >= 0.16:
                r = step * (0.14 + 0.30 * math.sqrt(bright))
                op = min(1.0, base_opacity * (0.35 + 0.65 * bright))
                out.append('<circle cx="%.1f" cy="%.1f" r="%.2f" fill="%s" fill-opacity="%.2f"/>'
                           % (cx + (col - 2) * step, cy + (row - 2) * step, r, fill, op))
    return out


def starfield_dots(color, max_opacity):
    """Subtle deterministic halftone stars across the card sky, fading away from the top-right."""
    out = []
    pitch = 24
    cols = WIDTH // pitch
    rows = HEIGHT // pitch
    for row in range(1, rows):
        for col in range(1, cols):
            h = ((row * 37 + col * 17) * 2654435761) & 0xFFFFFFFF
            if (h % 100) >= 34:
                continue
            cx = col * pitch
            cy = row * pitch
            if LEFT - 8 <= cx <= WIDTH - RIGHT + 8 and TOP - 6 <= cy <= BOTTOM + 6 and (h % 100) >= 14:
                continue
            twinkle = ((h >> 8) % 1000) / 1000.0
            bright = twinkle > 0.85
            r = 1.65 if bright else 0.85 + 0.55 * twinkle
            op = max_opacity * (0.95 if bright else 0.25 + 0.45 * twinkle)
            out.append('<circle cx="%d" cy="%d" r="%.2f" fill="%s" fill-opacity="%.2f"/>'
                       % (cx, cy, r, color, op))
    return out


def chart(days, today, dark):
    """The chart as SVG: a luminous step line of the running star count over a starry halftone card."""
    theme = THEMES[dark]
    first = (days[0] if days else today) - timedelta(days=1)
    span = max((today - first).days, 1)
    top, step = ceiling(len(days))
    x = lambda day: LEFT + (WIDTH - LEFT - RIGHT) * (day - first).days / span
    y = lambda count: BOTTOM - (BOTTOM - TOP) * count / top

    points = [(x(first), y(0))]
    for count, day in enumerate(days, 1):
        points += [(x(day), points[-1][1]), (x(day), y(count))]
    points.append((x(today), y(len(days))))
    line = ' '.join('%.1f,%.1f' % point for point in points)
    area = line + ' %.1f,%.1f %.1f,%.1f' % (x(today), y(0), x(first), y(0))

    rules = []
    for count in range(0, top + 1, step):
        dash = '' if count == 0 else ' stroke-dasharray="3 5"'
        rules.append('<line x1="%d" x2="%d" y1="%.1f" y2="%.1f" stroke="%s"%s/>'
                     % (LEFT, WIDTH - RIGHT, y(count), y(count), theme['rule'], dash))
        rules.append('<text x="%d" y="%.1f" text-anchor="end" font-size="12" fill="%s" style="font-variant-numeric:tabular-nums">%d</text>'
                     % (LEFT - 12, y(count) + 4, theme['soft'], count))
    ticks = []
    shown = '%Y-%m' if span > 180 else '%m-%d'
    marked = sorted({first + timedelta(days=round(span * part / 4)) for part in range(5)})
    for day in marked:
        anchor = 'start' if day == first else 'end' if day == today else 'middle'
        ticks.append('<text x="%.1f" y="%d" text-anchor="%s" font-size="12" fill="%s" style="font-variant-numeric:tabular-nums">%s</text>'
                     % (x(day), BOTTOM + 24, anchor, theme['soft'], day.strftime(shown)))
    end = points[-1]
    stars_bg = starfield_dots(theme['star'], theme['star_max'])
    accent_sparkles = (
        sparkle_dots(WIDTH - 196, 52, 22, theme['star'], 0.34 if dark else 0.22)
        + sparkle_dots(WIDTH - 246, 38, 12, theme['star'], 0.22 if dark else 0.14)
    )
    logo_dots = sparkle_dots(50, 52, 20, '#FFFFFF', 0.96)
    return '\n'.join([
        '<svg xmlns="http://www.w3.org/2000/svg" width="%d" height="%d" viewBox="0 0 %d %d" font-family="%s">'
        % (WIDTH, HEIGHT, WIDTH, HEIGHT, FACE),
        '<defs>',
        '<linearGradient id="sky" x1="0" y1="0" x2="0.4" y2="1">'
        '<stop offset="0" stop-color="%s"/><stop offset="0.52" stop-color="%s"/><stop offset="1" stop-color="%s"/>'
        '</linearGradient>' % theme['bg'],
        '<radialGradient id="sheen" cx="0.82" cy="0.12" r="0.65">'
        '<stop offset="0" stop-color="%s" stop-opacity="%s"/><stop offset="1" stop-color="%s" stop-opacity="0"/>'
        '</radialGradient>' % (theme['sheen'], theme['sheen_op'], theme['sheen']),
        '<linearGradient id="badgeSky" x1="0" y1="0" x2="0.35" y2="1">'
        '<stop offset="0" stop-color="#1F3A7A"/><stop offset="0.55" stop-color="#0E1D4C"/><stop offset="1" stop-color="#050A24"/>'
        '</linearGradient>',
        '<linearGradient id="stroke" x1="0" y1="0" x2="1" y2="0">'
        '<stop offset="0" stop-color="%s"/><stop offset="0.55" stop-color="%s"/><stop offset="1" stop-color="%s"/>'
        '</linearGradient>' % theme['line'],
        '<linearGradient id="area" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0" stop-color="%s" stop-opacity="%s"/><stop offset="1" stop-color="%s" stop-opacity="%s"/>'
        '</linearGradient>' % theme['area'],
        '<filter id="glow" x="-12%" y="-24%" width="124%" height="148%">'
        '<feGaussianBlur stdDeviation="3.2" result="blur"/>'
        '<feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge>'
        '</filter>',
        '<clipPath id="card"><rect x="1" y="1" width="%d" height="%d" rx="20"/></clipPath>' % (WIDTH - 2, HEIGHT - 2),
        '</defs>',
        '<g clip-path="url(#card)">',
        '<rect x="1" y="1" width="%d" height="%d" rx="20" fill="url(#sky)"/>' % (WIDTH - 2, HEIGHT - 2),
        '<rect x="1" y="1" width="%d" height="%d" rx="20" fill="url(#sheen)"/>' % (WIDTH - 2, HEIGHT - 2),
        *stars_bg,
        *accent_sparkles,
        '</g>',
        '<rect x="1" y="1" width="%d" height="%d" rx="20" fill="none" stroke="%s" stroke-width="1.2"/>'
        % (WIDTH - 2, HEIGHT - 2, theme['border']),
        '<rect x="32" y="34" width="36" height="36" rx="10" fill="url(#badgeSky)" stroke="rgba(255,255,255,0.16)" stroke-width="1"/>',
        *logo_dots,
        '<text x="79" y="47" font-size="12.5" font-weight="600" fill="%s" letter-spacing="0.02em">Starmeter · Star History</text>'
        % theme['soft'],
        '<text x="79" y="70" font-size="23" font-weight="700" fill="%s" style="font-variant-numeric:tabular-nums">★ %d</text>'
        % (theme['title'], len(days)),
        '<rect x="%d" y="38" width="98" height="26" rx="13" fill="%s" stroke="%s" stroke-width="1"/>'
        % (WIDTH - RIGHT - 98, theme['badge_bg'], theme['badge_border']),
        '<text x="%d" y="55" text-anchor="middle" font-size="12" font-weight="500" fill="%s" style="font-variant-numeric:tabular-nums">%s</text>'
        % (WIDTH - RIGHT - 49, theme['badge_text'], today.isoformat()),
        *rules,
        *ticks,
        '<polygon points="%s" fill="url(#area)"/>' % area,
        '<polyline points="%s" fill="none" stroke="url(#stroke)" stroke-width="2.8" stroke-linejoin="round" stroke-linecap="round"%s/>'
        % (line, ' filter="url(#glow)"' if dark else ''),
        '<circle cx="%.1f" cy="%.1f" r="8.5" fill="%s" fill-opacity="%s"/>'
        % (end[0], end[1], theme['dot_fill'], '0.26' if dark else '0.18'),
        '<circle cx="%.1f" cy="%.1f" r="4.4" fill="%s" stroke="%s" stroke-width="2"/>'
        % (end[0], end[1], theme['dot_fill'], theme['dot_ring']),
        '</svg>',
        '',
    ])


def main():
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    days = starred(sys.argv[1], os.environ.get('GITHUB_TOKEN') or os.environ.get('GH_TOKEN'))
    today = datetime.now(timezone.utc).date()
    folder = Path(sys.argv[2])
    folder.mkdir(parents=True, exist_ok=True)
    (folder / 'stars.svg').write_text(chart(days, today, False), encoding='utf-8')
    (folder / 'stars-dark.svg').write_text(chart(days, today, True), encoding='utf-8')
    print('%d stars, drawn to %s' % (len(days), folder))


if __name__ == '__main__':
    main()
