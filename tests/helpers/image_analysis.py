#!/usr/bin/env python3
"""Screenshot analysis helpers for the real-device UIAutomator test suite.

Usage:
  python image_analysis.py stats <png> [--json]
  python image_analysis.py compare <before.png> <after.png> [--json]

Only Pillow is required. The central app content area is analysed while the
status/navigation bars are excluded. All output is ASCII JSON so it can be
parsed by Windows PowerShell 5.1.
"""

import json
import sys
import warnings

from PIL import Image, ImageChops

# Pillow 11+ deprecates getdata() with a warning; stdout must stay clean ASCII JSON.
warnings.filterwarnings("ignore", category=DeprecationWarning)

TOP_FRAC = 0.08
BOTTOM_FRAC = 0.97
LEFT_FRAC = 0.02
RIGHT_FRAC = 0.98
MAX_ANALYSIS_WIDTH = 360
DIFF_THRESHOLD = 8


def load_rgb(path):
    with Image.open(path) as img:
        return img.convert("RGB")


def content_crop(img, top_frac=TOP_FRAC, bottom_frac=BOTTOM_FRAC):
    w, h = img.size
    left = int(w * LEFT_FRAC)
    right = max(left + 1, int(w * RIGHT_FRAC))
    top = int(h * top_frac)
    bottom = max(top + 1, int(h * bottom_frac))
    return img.crop((left, top, right, bottom))


def stats(path):
    img = load_rgb(path)
    w, h = img.size
    crop = content_crop(img)
    if crop.width > MAX_ANALYSIS_WIDTH:
        scale = MAX_ANALYSIS_WIDTH / float(crop.width)
        crop_small = crop.resize(
            (MAX_ANALYSIS_WIDTH, max(1, int(round(crop.height * scale)))),
            Image.Resampling.BILINEAR,
        )
    else:
        crop_small = crop

    pixels = list(crop_small.getdata())
    total = max(1, len(pixels))
    non_black = 0
    warm = 0
    sum_r = sum_g = sum_b = 0
    for r, g, b in pixels:
        sum_r += r
        sum_g += g
        sum_b += b
        if max(r, g, b) > 20:
            non_black += 1
        # Warm wood palette: brown/orange with red > green > blue.
        if r >= 55 and r > g and g > b and (r - b) >= 20:
            warm += 1

    center_pixel = img.getpixel((w // 2, h // 2))
    return {
        "width": w,
        "height": h,
        "content_size": [crop.width, crop.height],
        "mean_rgb": [round(sum_r / total, 2), round(sum_g / total, 2), round(sum_b / total, 2)],
        "center_rgb": list(center_pixel),
        "non_black_fraction": round(non_black / total, 5),
        "non_black_pixels": non_black,
        "warm_fraction": round(warm / total, 5),
        "warm_pixels": warm,
        "sample_pixels": total,
    }


def compare(before_path, after_path):
    before = content_crop(load_rgb(before_path))
    after = content_crop(load_rgb(after_path))
    if before.size != after.size:
        after = after.resize(before.size, Image.Resampling.BILINEAR)

    if before.width > 540:
        scale = 540 / float(before.width)
        size = (540, max(1, int(round(before.height * scale))))
        before = before.resize(size, Image.Resampling.BILINEAR)
        after = after.resize(size, Image.Resampling.BILINEAR)

    diff = ImageChops.difference(before, after)
    pixels = list(diff.getdata())
    total = max(1, len(pixels))
    changed = 0
    abs_sum = 0
    for r, g, b in pixels:
        if max(r, g, b) > DIFF_THRESHOLD:
            changed += 1
        abs_sum += r + g + b

    mask = diff.convert("L").point(lambda value: 255 if value > DIFF_THRESHOLD else 0)
    bbox = mask.getbbox()
    return {
        "before": before_path,
        "after": after_path,
        "comparison_size": [before.width, before.height],
        "diff_threshold": DIFF_THRESHOLD,
        "changed_pixels": changed,
        "total_pixels": total,
        "changed_fraction": round(changed / total, 6),
        "mean_abs_diff": round(abs_sum / (total * 3), 4),
        "bbox": list(bbox) if bbox else None,
    }


def main(argv):
    if len(argv) < 3:
        print(json.dumps({"error": "usage: image_analysis.py stats <png> | compare <before> <after>"}))
        return 2
    mode = argv[1]
    try:
        if mode == "stats":
            result = stats(argv[2])
        elif mode == "compare":
            if len(argv) < 4:
                print(json.dumps({"error": "compare requires two image paths"}))
                return 2
            result = compare(argv[2], argv[3])
        else:
            print(json.dumps({"error": "unknown mode: " + mode}))
            return 2
    except Exception as exc:  # pragma: no cover - surfaced to PowerShell
        print(json.dumps({"error": str(exc)}))
        return 1
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
