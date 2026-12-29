# /// script
# requires-python = ">=3.11"
# dependencies = ["fonttools==4.69.1", "brotli==1.2.1"]
# ///
"""Rebuild the small web fonts from the bundled OFL originals with uv run."""
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

# Cover site copy, code examples and controls. Keep the full fonts available
# for all other characters in scripts, search queries and engine output.
ranges = "0020-00FF,0300-036F,03BB,03C0,2000-206F,2190-2199,2212,2318"
root = Path(__file__).resolve().parents[1]
css = (root / "src/styles/global.css").read_text()
assert css.count("unicode-range:" + ",".join("U+" + r for r in ranges.split(","))) == 3

for name in ["Inter-Regular", "Inter-SemiBold", "JetBrainsMono-Regular"]:
    source = root / "public/fonts" / f"{name}.ttf"
    target = source.with_suffix(".woff2")
    subset.main([
        str(source), f"--output-file={target}", f"--unicodes={ranges}",
        "--flavor=woff2", "--layout-features=*", "--name-IDs=*",
        "--no-recalc-timestamp", "--no-ignore-missing-glyphs",
    ])
    with TTFont(source) as original, TTFont(target) as compact:
        expected = set(original.getBestCmap()) & set(subset.parse_unicodes(ranges))
        assert compact.getBestCmap().keys() == expected
    print(name, source.stat().st_size, target.stat().st_size)
