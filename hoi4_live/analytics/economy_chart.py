"""The picture of the economy graph: a 1920x1080 PNG with Pillow, readable on a 1080p stream.

Several saves give a line per country, named at its end with its last value. A stretch without a save is dashed, never
drawn as measured. One save gives a bar per country. No axis is cut: values start at zero.

Colors belong to countries, not to ranks: the majors have fixed ones, so the same country keeps its color from one
picture to the next. The eight hues and their order are a palette checked for color-blind viewers; every line is also
named, so color is never the only way to tell them apart."""

import math

from . import gamehour

SIZE = (1920, 1080)
MAX_COUNTRIES = 8
SURFACE, INK, INK_2, GRID, AXIS = "#ffffff", "#191919", "#5c5c5c", "#e8e8e8", "#bdbdbd"
PALETTE = ("#257de0", "#f47230", "#00b894", "#f2a600", "#ee7fac", "#008a17", "#6a4ce2", "#ec4647")
# the four largest powers have the four hues that stay furthest apart for color-blind viewers
HOME = {"USA": 0, "FRA": 1, "JAP": 2, "GER": 3, "ENG": 4, "ITA": 5, "CHI": 6, "SOV": 7}
FREE = (5, 6, 1, 2, 4, 3, 0, 7)        # for every other country: first the hues furthest from those four
MONTHS = ("Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec")
FONTS = {False: ("segoeui.ttf", "arial.ttf", "Arial.ttf", "DejaVuSans.ttf", "LiberationSans-Regular.ttf"),
         True: ("seguisb.ttf", "arialbd.ttf", "Arial Bold.ttf", "DejaVuSans-Bold.ttf", "LiberationSans-Bold.ttf")}
PLOT = (140, 210, 1296, 900)           # left, top, right, bottom of the plot area
SCALE = 2                              # marks are drawn twice as large and reduced: smooth edges


def font(size, bold=False):
    from PIL import ImageFont
    for name in FONTS[bold]:
        try:
            return ImageFont.truetype(name, size)
        except OSError:
            continue
    try:
        return ImageFont.load_default(size)
    except TypeError:                                          # Pillow before 10.1 has one small default font
        return ImageFont.load_default()


def colors(tags):
    """{tag: hex}: a major's own color, for the others the free ones in order."""
    out = {t: PALETTE[HOME[t]] for t in tags if t in HOME}
    free = [PALETTE[i] for i in FREE if PALETTE[i] not in out.values()]
    for t in tags:
        if t not in out:
            out[t] = free.pop(0)
    return out


def date_text(hour):
    y, m, d = gamehour.text(hour).split(".")[:3]
    return "%d %s %d" % (int(d), MONTHS[int(m) - 1], int(y))


def value_text(value, estimate=False):
    if estimate:
        return "~{:,}".format(int(round(value)))
    return "{:,}".format(int(round(value)))


def value_ticks(top):
    """Round steps from zero to at least ``top``, four to seven of them."""
    top = max(top, 4)
    raw = top / 5.0
    base = 10 ** math.floor(math.log10(raw))
    step = max(1, int(next(k * base for k in (1, 2, 5, 10) if k * base >= raw)))
    return [step * i for i in range(int(math.ceil(top / float(step))) + 1)]


def month_ticks(first, last, most=9):
    """[(hour, label)] on first days of months, or the two end dates for a span without two of them."""
    y, m = (int(x) for x in gamehour.text(first).split(".")[:2])
    starts = []
    while True:
        h = gamehour.hour("%d.%d.1.1" % (y, m))
        if h > last:
            break
        if h >= first - 24:
            starts.append((h, y, m))
        y, m = (y + 1, 1) if m == 12 else (y, m + 1)
    if len(starts) < 2:
        return [(first, date_text(first)), (last, date_text(last))]
    for step in (1, 2, 3, 6, 12, 24, 60, 120, 240):
        picked = [(h, y, m) for h, y, m in starts if (y * 12 + m - 1) % step == 0]
        if len(picked) <= most:
            break
    return [(h, "%s %d" % (MONTHS[m - 1], y)) for h, y, m in picked or starts[:1]]


def _fit(draw, text, fnt, width):
    if draw.textlength(text, font=fnt) <= width:
        return text
    while text and draw.textlength(text + "...", font=fnt) > width:
        text = text[:-1]
    return text.rstrip() + "..."


def _name(draw, xy, text, width, size, anchor):
    """A country's name: a long one in smaller letters before it is cut."""
    while size > 24 and draw.textlength(text, font=font(size)) > width:
        size -= 2
    draw.text(xy, _fit(draw, text, font(size), width), font=font(size), fill=INK, anchor=anchor)


def _spread(wanted, gap, top, bottom):
    """Label heights as near as possible to ``wanted`` (ascending) with ``gap`` between them."""
    # Remove the required gaps, pool neighbours that would cross, then put the gaps back.
    groups = []
    for i, y in enumerate(wanted):
        groups.append((y - i * gap, 1))
        while len(groups) > 1 and groups[-2][0] > groups[-1][0]:
            b, n = groups.pop()
            a, m = groups.pop()
            groups.append(((a * m + b * n) / (m + n), m + n))
    ceiling = bottom - (len(wanted) - 1) * gap
    levels = [max(top, min(ceiling, y)) for y, count in groups for _ in range(count)]
    return [y + i * gap for i, y in enumerate(levels)]


def _clearance(series, at):
    """Vertical distance to the closest other observation at each save, in pixels."""
    by_hour = {}
    for s in series:
        for h, v in s["points"]:
            by_hour.setdefault(h, []).append((at(h, v)[1], s["tag"]))
    gaps = {}
    for h, rows in by_hour.items():
        rows.sort()
        for (a, tag), (b, other) in zip(rows, rows[1:]):
            gaps[tag, h] = min(gaps.get((tag, h), math.inf), b - a)
            gaps[other, h] = b - a
    return gaps


def _dashed(draw, a, b, fill, width, on=16, off=14):
    length = math.hypot(b[0] - a[0], b[1] - a[1])
    if not length:
        return
    ux, uy, at = (b[0] - a[0]) / length, (b[1] - a[1]) / length, 0.0
    while at < length:
        end = min(at + on, length)
        draw.line([(a[0] + ux * at, a[1] + uy * at), (a[0] + ux * end, a[1] + uy * end)], fill=fill, width=width)
        at += on + off


def _frame(title, subtitle, estimate, notes):
    from PIL import Image, ImageDraw
    img = Image.new("RGB", SIZE, SURFACE)
    draw = ImageDraw.Draw(img)
    draw.text((60, 44), _fit(draw, title, font(54, True), SIZE[0] - 120), font=font(54, True), fill=INK)
    x = 62
    if estimate:
        tag = "ESTIMATE, not calibrated"
        width = draw.textlength(tag, font=font(28, True))
        draw.rounded_rectangle([x, 121, x + width + 32, 165], radius=8, fill="#fde9c4")
        draw.text((x + 16, 143), tag, font=font(28, True), fill=INK, anchor="lm")
        x += width + 52
    draw.text((x, 143), _fit(draw, subtitle, font(30), SIZE[0] - x - 60), font=font(30), fill=INK_2, anchor="lm")
    for i, note in enumerate(notes[:2]):
        draw.text((62, 1000 + 36 * i), _fit(draw, note, font(24), SIZE[0] - 124), font=font(24), fill=INK_2,
                  anchor="lm")
    return img


def lines(series, title, subtitle, notes=(), estimate=False, *, first_hour=None):
    """``series``: [{tag, name, points: [(hour, value)], dashed: set of the indexes whose step from the point before
    has no save}]. -> a PIL image."""
    from PIL import Image, ImageDraw
    left, top, right, bottom = PLOT
    # A new country may appear only in the last save. The axis still spans the entire test.
    first = first_hour if first_hour is not None else min(s["points"][0][0] for s in series)
    last = max(s["points"][-1][0] for s in series)
    ticks = value_ticks(max(v for s in series for _h, v in s["points"]))

    def at(h, v):
        return left + (right - left) * (h - first) / float(last - first), bottom - (bottom - top) * v / float(ticks[-1])

    img = _frame(title, subtitle, estimate, list(notes))
    draw = ImageDraw.Draw(img)
    for v in ticks:
        y = at(first, v)[1]
        draw.line([(left, y), (right, y)], fill=AXIS if v == 0 else GRID, width=2)
        draw.text((left - 18, y), "{:,}".format(v), font=font(28), fill=INK_2, anchor="rm")
    for h, label in month_ticks(first, last):
        x = at(h, 0)[0]
        draw.line([(x, bottom), (x, bottom + 10)], fill=AXIS, width=2)
        draw.text((x, bottom + 42), label, font=font(28), fill=INK_2, anchor="ms")

    paint = colors([s["tag"] for s in series])
    big = img.resize((SIZE[0] * SCALE, SIZE[1] * SCALE), Image.NEAREST)
    pen = ImageDraw.Draw(big)
    many = max(len(s["points"]) for s in series) > 40

    def dot(p, radius, fill):
        x, y, r = p[0] * SCALE, p[1] * SCALE, radius * SCALE
        pen.ellipse([x - r, y - r, x + r, y + r], fill=fill)

    clearance = _clearance(series, at)
    ordered = sorted(series, key=lambda s: s["points"][-1][1])  # the largest is drawn last, on top
    for s in ordered:
        pts = [at(h, v) for h, v in s["points"]]
        gaps = [clearance.get((s["tag"], h), math.inf) for h, _ in s["points"]]
        for i in range(1, len(pts)):
            a, b = ([c * SCALE for c in p] for p in (pts[i - 1], pts[i]))
            # Leave white space between close readings without moving the data.
            gap = min(gaps[i - 1], gaps[i])
            width = round(SCALE * max(2, min(5, 0.65 * gap)))
            if i in s.get("dashed", ()):
                _dashed(pen, a, b, paint[s["tag"]], min(width, 4 * SCALE), 14 * SCALE, 12 * SCALE)
            else:
                pen.line([tuple(a), tuple(b)], fill=paint[s["tag"]], width=width)
        for i, p in enumerate(pts):
            if gaps[i] < 20:
                # A lone observation or the end of a dashed gap still needs a mark.
                dot(p, max(1, min(5, gaps[i] / 3)), paint[s["tag"]])
            elif i == len(pts) - 1 or not many:
                dot(p, 10 if i == len(pts) - 1 else 7, SURFACE)
                dot(p, 7.5 if i == len(pts) - 1 else 5, paint[s["tag"]])

    ends = sorted(series, key=lambda s: -s["points"][-1][1])
    wanted = [at(*s["points"][-1])[1] for s in ends]
    heights = _spread(wanted, 62, top + 10, bottom - 6)
    column = right + 148
    for s, y_end, y in zip(ends, wanted, heights):
        color = paint[s["tag"]]
        path = [(right + 12, y_end), (right + 24, y_end), (column - 20, y), (column + 4, y)]
        pen.line([(x * SCALE, yy * SCALE) for x, yy in path], fill=color, width=2 * SCALE, joint="curve")
        dot((column + 4, y), 7, color)
    img = big.resize(SIZE, Image.LANCZOS)
    draw = ImageDraw.Draw(img)
    for s, y in zip(ends, heights):
        value = value_text(s["points"][-1][1], estimate)
        room = SIZE[0] - 40 - (column + 22)
        draw.text((SIZE[0] - 40, y), value, font=font(32, True), fill=INK, anchor="rm")
        _name(draw, (column + 22, y), s["name"], room - draw.textlength(value, font=font(32, True)) - 16, 32, "lm")
    return img


def bars(series, title, subtitle, notes=(), estimate=False):
    """One value per country: horizontal bars, the largest first. -> a PIL image."""
    from PIL import Image, ImageDraw
    img = _frame(title, subtitle, estimate, list(notes))
    draw = ImageDraw.Draw(img)
    rows = sorted(series, key=lambda s: -s["points"][-1][1])
    left, right, top, bottom = 500, SIZE[0] - 240, 220, 950
    step = min(100, (bottom - top) / float(len(rows)))
    most = max(max(s["points"][-1][1] for s in rows), 1)
    big = img.resize((SIZE[0] * SCALE, SIZE[1] * SCALE), Image.NEAREST)
    pen = ImageDraw.Draw(big)
    for i, s in enumerate(rows):
        y, half = top + step * (i + 0.5), min(24, step * 0.3)
        end = left + (right - left) * s["points"][-1][1] / float(most)
        if end - left >= 1:
            radius = min(8, (end - left) / 2.0)
            box = [c * SCALE for c in (left, y - half, end, y + half)]
            pen.rounded_rectangle(box, radius=radius * SCALE, fill=PALETTE[0])
            pen.rectangle([box[0], box[1], (end - radius) * SCALE, box[3]], fill=PALETTE[0])   # square at the zero line
    pen.line([(left * SCALE, top * SCALE), (left * SCALE, (top + step * len(rows)) * SCALE)], fill=AXIS, width=2 * SCALE)
    img = big.resize(SIZE, Image.LANCZOS)
    draw = ImageDraw.Draw(img)
    for i, s in enumerate(rows):
        y, value = top + step * (i + 0.5), s["points"][-1][1]
        _name(draw, (left - 24, y), s["name"], left - 90, 34, "rm")
        draw.text((left + (right - left) * value / float(most) + 18, y), value_text(value, estimate),
                  font=font(34, True), fill=INK, anchor="lm")
    return img
