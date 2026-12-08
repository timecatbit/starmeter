#!/usr/bin/env python3
"""The READMEs' star chart: the repository's GitHub stars over time on Starmeter's own night sky (the app icon's
gradient by night, the web view's pale sky by day), with the app icon itself in the corner, into stars.svg and
stars-dark.svg.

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
import re
import sys
import urllib.request

# The app icon as the panel, the site and the share pictures draw it (用户：github的星星追踪用的为什么不是我们的logo？).
ICON = Path(__file__).resolve().parent.parent / 'assets' / 'starmeter-small.svg'

THEMES = {
    # By day: the web view's pale sky, the line in the panel's blue.
    False: {
        'bg': ('#E6ECFF', '#F1F2FF', '#FBFBFF'),
        'sheen': ('#FFFFFF', '0.9'),
        'border': 'rgba(31, 58, 122, 0.12)',
        'star': ('#3B5BDB', 0.16),
        'title': '#14204A',
        'soft': 'rgba(20, 32, 74, 0.56)',
        'rule': 'rgba(31, 58, 122, 0.11)',
        'line': ('#3B5BDB', '#5B7CFA'),
        'area': ('#4C6EF5', '0.20', '#4C6EF5', '0'),
        'dot': '#3B5BDB',
        'ring': '#FFFFFF',
        'halo': '0.16',
    },
    # By night: the app icon's own gradient, the line in the light of its stars.
    True: {
        'bg': ('#1F3A7A', '#0E1D4C', '#050A24'),
        'sheen': ('#C4D8FF', '0.16'),
        'border': 'rgba(196, 216, 255, 0.14)',
        'star': ('#DEE8FC', 0.55),
        'title': '#F4F7FF',
        'soft': 'rgba(214, 226, 255, 0.62)',
        'rule': 'rgba(214, 226, 255, 0.12)',
        'line': ('#9DB8FF', '#E6EEFF'),
        'area': ('#9DB8FF', '0.26', '#9DB8FF', '0'),
        'dot': '#FFFFFF',
        'ring': '#0E1D4C',
        'halo': '0.22',
    },
}
WIDTH, HEIGHT = 800, 340
LEFT, RIGHT, TOP, BOTTOM = 60, 40, 118, 282
FACE = "-apple-system, BlinkMacSystemFont, 'SF Pro Display', 'Segoe UI', 'Helvetica Neue', Arial, sans-serif"
NUMBERS = 'font-variant-numeric:tabular-nums'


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


def icon(x, y, size):
    """The app icon, cropped to its rounded square, its gradients' names kept apart from the chart's."""
    text = ICON.read_text(encoding='utf-8')
    inner = text[text.index('>') + 1:text.rindex('</svg>')]
    inner = re.sub(r'id="([^"]+)"', r'id="icon-\1"', inner).replace('url(#', 'url(#icon-')
    return '<svg x="%d" y="%d" width="%d" height="%d" viewBox="100 100 824 824">%s</svg>' % (x, y, size, size, inner)


def sky_stars(color, opacity):
    """A few small stars in the sky above the curve, the same every day, as the web view's sky has them."""
    out = []
    for i in range(16):
        h = (i * 2654435761 + 97) & 0xFFFFFFFF
        cx = 300 + (h % 360)
        cy = 22 + ((h >> 9) % 74)
        r = 0.7 + ((h >> 17) % 10) / 10
        out.append('<circle cx="%d" cy="%d" r="%.1f" fill="%s" fill-opacity="%.2f"/>'
                   % (cx, cy, r, color, opacity * (0.35 + ((h >> 21) % 65) / 100)))
    return out


def sparkle(cx, cy, size, color, opacity):
    """A four-pointed star, the web view's sparkle."""
    a, b = size, size * 0.22
    return ('<path d="M%.1f %.1f Q%.1f %.1f %.1f %.1f Q%.1f %.1f %.1f %.1f Q%.1f %.1f %.1f %.1f Q%.1f %.1f %.1f %.1fZ" '
            'fill="%s" fill-opacity="%.2f"/>'
            % (cx, cy - a, cx + b, cy - b, cx + a, cy, cx + b, cy + b, cx, cy + a, cx - b, cy + b, cx - a, cy,
               cx - b, cy - b, cx, cy - a, color, opacity))


def monotone(points):
    """A smooth path through the points that never overshoots them (Fritsch–Carlson), as the panel's curves are."""
    if len(points) < 2:
        return 'M%.1f,%.1f' % points[0]
    n = len(points)
    dx = [points[i + 1][0] - points[i][0] for i in range(n - 1)]
    slope = [(points[i + 1][1] - points[i][1]) / dx[i] if dx[i] else 0 for i in range(n - 1)]
    tangent = [slope[0]] + [0 if slope[i - 1] * slope[i] <= 0 else (slope[i - 1] + slope[i]) / 2 for i in range(1, n - 1)] + [slope[-1]]
    for i in range(n - 1):
        if slope[i] == 0:
            tangent[i] = tangent[i + 1] = 0
            continue
        a, b = tangent[i] / slope[i], tangent[i + 1] / slope[i]
        if a * a + b * b > 9:
            t = 3 / math.sqrt(a * a + b * b)
            tangent[i], tangent[i + 1] = t * a * slope[i], t * b * slope[i]
    path = ['M%.1f,%.1f' % points[0]]
    for i in range(n - 1):
        (x0, y0), (x1, y1) = points[i], points[i + 1]
        h = dx[i] / 3
        path.append('C%.1f,%.1f %.1f,%.1f %.1f,%.1f' % (x0 + h, y0 + tangent[i] * h, x1 - h, y1 - tangent[i + 1] * h, x1, y1))
    return ' '.join(path)


def chart(days, today, dark):
    """The chart as SVG: the running star count as a smooth line from the first star to today, shaded beneath."""
    theme = THEMES[dark]
    first = (days[0] if days else today) - timedelta(days=1)
    span = max((today - first).days, 1)
    top, step = ceiling(len(days))
    x = lambda day: LEFT + (WIDTH - LEFT - RIGHT) * (day - first).days / span
    y = lambda count: BOTTOM - (BOTTOM - TOP) * count / top

    # One point a day a star came, at that day's running count; the line runs on flat to today.
    counts = {}
    for count, day in enumerate(days, 1):
        counts[day] = count
    points = [(x(first), y(0))] + [(x(day), y(count)) for day, count in sorted(counts.items())]
    if points[-1][0] < x(today) - 0.5:
        points.append((x(today), y(len(days))))
    line = monotone(points)
    area = '%s L%.1f,%.1f L%.1f,%.1fZ' % (line, points[-1][0], y(0), points[0][0], y(0))

    rules = []
    for count in range(0, top + 1, step):
        solid = count == 0
        rules.append('<line x1="%d" x2="%d" y1="%.1f" y2="%.1f" stroke="%s" stroke-width="1"%s/>'
                     % (LEFT, WIDTH - RIGHT, y(count), y(count), theme['rule'], '' if solid else ' stroke-dasharray="2 6"'))
        rules.append('<text x="%d" y="%.1f" text-anchor="end" font-size="13" fill="%s" style="%s">%d</text>'
                     % (LEFT - 14, y(count) + 4.5, theme['soft'], NUMBERS, count))
    ticks = []
    shown = '%Y-%m' if span > 180 else '%m-%d'
    marked = sorted({first + timedelta(days=round(span * part / 4)) for part in range(5)})
    for day in marked:
        anchor = 'start' if day == first else 'end' if day == today else 'middle'
        ticks.append('<text x="%.1f" y="%d" text-anchor="%s" font-size="13" fill="%s" style="%s">%s</text>'
                     % (x(day), BOTTOM + 30, anchor, theme['soft'], NUMBERS, day.strftime(shown)))
    end = points[-1]
    star, star_opacity = theme['star']
    return '\n'.join([
        '<svg xmlns="http://www.w3.org/2000/svg" width="%d" height="%d" viewBox="0 0 %d %d" font-family="%s">'
        % (WIDTH, HEIGHT, WIDTH, HEIGHT, FACE),
        '<defs>',
        '<linearGradient id="sky" x1="0" y1="0" x2="0.35" y2="1">'
        '<stop offset="0" stop-color="%s"/><stop offset="0.55" stop-color="%s"/><stop offset="1" stop-color="%s"/>'
        '</linearGradient>' % theme['bg'],
        '<radialGradient id="sheen" cx="0.2" cy="0" r="0.85">'
        '<stop offset="0" stop-color="%s" stop-opacity="%s"/><stop offset="1" stop-color="%s" stop-opacity="0"/>'
        '</radialGradient>' % (theme['sheen'][0], theme['sheen'][1], theme['sheen'][0]),
        '<linearGradient id="stroke" x1="0" y1="0" x2="1" y2="0">'
        '<stop offset="0" stop-color="%s"/><stop offset="1" stop-color="%s"/></linearGradient>' % theme['line'],
        '<linearGradient id="area" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0" stop-color="%s" stop-opacity="%s"/><stop offset="1" stop-color="%s" stop-opacity="%s"/>'
        '</linearGradient>' % theme['area'],
        '<clipPath id="card"><rect x="1" y="1" width="%d" height="%d" rx="22"/></clipPath>' % (WIDTH - 2, HEIGHT - 2),
        '</defs>',
        '<g clip-path="url(#card)">',
        '<rect width="%d" height="%d" fill="url(#sky)"/>' % (WIDTH, HEIGHT),
        '<rect width="%d" height="%d" fill="url(#sheen)"/>' % (WIDTH, HEIGHT),
        *sky_stars(star, star_opacity),
        sparkle(560, 44, 7, star, star_opacity),
        sparkle(452, 76, 4.5, star, star_opacity * 0.7),
        '</g>',
        '<rect x="1" y="1" width="%d" height="%d" rx="22" fill="none" stroke="%s" stroke-width="1.2"/>'
        % (WIDTH - 2, HEIGHT - 2, theme['border']),
        icon(30, 26, 56),
        '<text x="100" y="52" font-size="22" font-weight="700" fill="%s" letter-spacing="-0.01em">Starmeter</text>'
        % theme['title'],
        '<text x="100" y="75" font-size="14" font-weight="500" fill="%s">GitHub stars</text>' % theme['soft'],
        '<text x="%d" y="58" text-anchor="end" font-size="36" font-weight="700" fill="%s" style="%s">%d</text>'
        % (WIDTH - RIGHT, theme['title'], NUMBERS, len(days)),
        '<text x="%d" y="80" text-anchor="end" font-size="13" fill="%s" style="%s">%s</text>'
        % (WIDTH - RIGHT, theme['soft'], NUMBERS, today.isoformat()),
        *rules,
        *ticks,
        '<path d="%s" fill="url(#area)"/>' % area,
        '<path d="%s" fill="none" stroke="url(#stroke)" stroke-width="3" stroke-linejoin="round" stroke-linecap="round"/>' % line,
        '<circle cx="%.1f" cy="%.1f" r="10" fill="%s" fill-opacity="%s"/>' % (end[0], end[1], theme['dot'], theme['halo']),
        '<circle cx="%.1f" cy="%.1f" r="5" fill="%s" stroke="%s" stroke-width="2.2"/>' % (end[0], end[1], theme['dot'], theme['ring']),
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
