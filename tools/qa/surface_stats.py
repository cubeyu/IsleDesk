# 统计 ULW 源位图的像素特征：非黑占比 / 图标区亮度方差 / 面板 alpha 均值
# 用法: python tools/qa/surface_stats.py <bmp> [<bmp> ...]
import struct
import sys


def load(path):
    with open(path, "rb") as f:
        b = f.read()
    off = struct.unpack_from("<I", b, 10)[0]
    w = struct.unpack_from("<i", b, 18)[0]
    h = abs(struct.unpack_from("<i", b, 22)[0])
    px = []
    for y in range(h):
        row = []
        for x in range(w):
            o = off + ((h - 1 - y) * w + x) * 4
            bl, g, r, a = b[o], b[o + 1], b[o + 2], b[o + 3]
            row.append((r, g, bl, a))
        px.append(row)
    return w, h, px


def stats(path):
    w, h, px = load(path)
    # 面板内部取样区：避开阴影外圈与圆角（20%~80% x, 25%~75% y）
    x0, x1 = int(w * 0.2), int(w * 0.8)
    y0, y1 = int(h * 0.25), int(h * 0.75)
    total = 0
    nonblack = 0
    alpha_sum = 0
    lumas = []
    for y in range(y0, y1):
        for x in range(x0, x1):
            r, g, b, a = px[y][x]
            total += 1
            if max(r, g, b) > 8:
                nonblack += 1
            alpha_sum += a
            lumas.append(0.2126 * r + 0.7152 * g + 0.0722 * b)
    mean = sum(lumas) / len(lumas)
    var = sum((v - mean) ** 2 for v in lumas) / len(lumas)
    return {
        "w": w,
        "h": h,
        "nonblack": nonblack / total,
        "alpha": alpha_sum / total / 255.0,
        "luma_var": var,
        "luma_mean": mean,
    }


if __name__ == "__main__":
    for path in sys.argv[1:]:
        s = stats(path)
        print(
            f"{path}: {s['w']}x{s['h']} nonblack={s['nonblack']:.3f} "
            f"alpha={s['alpha']:.3f} luma_mean={s['luma_mean']:.1f} luma_var={s['luma_var']:.0f}"
        )