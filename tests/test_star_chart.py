"""The READMEs' star chart (scripts/star_chart.py): a running count of stars, drawn whole, with a round axis and the app
icon in its corner."""
from datetime import date
import importlib.util
from pathlib import Path
import re
import unittest
import xml.dom.minidom

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('star_chart', ROOT / 'scripts/star_chart.py')
star_chart = importlib.util.module_from_spec(spec)
spec.loader.exec_module(star_chart)


class StarChartTests(unittest.TestCase):
    def test_the_count_climbs_with_each_star_and_runs_on_to_today(self):
        days = [date(2026, 11, 6), date(2026, 11, 10), date(2026, 11, 10)]
        y = lambda count: star_chart.BOTTOM - (star_chart.BOTTOM - star_chart.TOP) * count / star_chart.ceiling(len(days))[0]
        for dark in (False, True):
            svg = star_chart.chart(days, date(2026, 11, 21), dark)
            paths = xml.dom.minidom.parseString(svg).getElementsByTagName('path')
            line = next(p.getAttribute('d') for p in paths if p.getAttribute('stroke') == 'url(#stroke)')
            ends = [tuple(float(v) for v in point.split(',')) for point in re.findall(r'(-?[\d.]+,-?[\d.]+)(?= C| ?$)', line)]
            # From nothing the day before the first star, through each day's running count, flat on to today.
            self.assertEqual(ends[0][1], y(0))
            self.assertEqual([round(point[1], 1) for point in ends[1:]], [round(y(1), 1), round(y(3), 1), round(y(3), 1)])
            self.assertEqual(ends[-1][0], star_chart.WIDTH - star_chart.RIGHT)
            # Never above the count it reaches nor under nothing: the curve keeps to the stars it counts.
            numbers = [float(v) for v in re.findall(r'-?[\d.]+', line)][1::2]
            self.assertTrue(all(y(3) - 0.05 <= v <= y(0) + 0.05 for v in numbers))
            self.assertIn('>3</text>', svg)

    def test_the_corner_is_the_app_icon_itself(self):
        svg = star_chart.chart([date(2026, 11, 6)], date(2026, 11, 21), True)
        icon = (ROOT / 'assets/starmeter-small.svg').read_text(encoding='utf-8')
        self.assertIn('viewBox="100 100 824 824"', svg)
        self.assertIn('url(#icon-bg)', svg)
        self.assertEqual(svg.count('<circle cx="512" cy="512"'), icon.count('<circle cx="512" cy="512"'))

    def test_no_star_yet_and_one_day_still_draw(self):
        for days, today in (([], date(2026, 11, 21)), ([date(2026, 11, 21)], date(2026, 11, 21))):
            xml.dom.minidom.parseString(star_chart.chart(days, today, False))

    def test_the_axis_rises_in_round_steps(self):
        self.assertEqual(star_chart.ceiling(0), (5, 1))
        self.assertEqual(star_chart.ceiling(6), (6, 2))
        self.assertEqual(star_chart.ceiling(37), (40, 10))
        self.assertEqual(star_chart.ceiling(1234), (1500, 500))


if __name__ == '__main__':
    unittest.main()
