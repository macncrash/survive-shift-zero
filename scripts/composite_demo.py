#!/usr/bin/env python3
"""
Composite the authentic SURVIVE // SHIFT ZERO industrial HUD, live NVIDIA SimReady
Telemetry Scanner, rotating 2D Radar Minimap, and step-by-step How-To-Play banners
onto raw_3d.mp4 + demo_audio.wav -> media/survive_demo.mp4 (H.264 + AAC, < 45s).
"""
import json
import math
import os
import pathlib
import subprocess
import sys
from PIL import Image, ImageDraw, ImageFont

W, H = 1280, 720
FONT_DISP = "/System/Library/Fonts/Supplemental/DIN Alternate Bold.ttf"
FONT_COND = "/System/Library/Fonts/Supplemental/DIN Condensed Bold.ttf"
FONT_MONO = "/System/Library/Fonts/SFNSMono.ttf"

AMBER = (245, 158, 11, 255)
CYAN = (56, 189, 248, 255)
RED = (239, 68, 68, 255)
RED_SOFT = (252, 165, 165, 255)
GREEN = (74, 222, 128, 255)
TEXT = (232, 237, 243, 255)
MUTED = (163, 176, 192, 255)
PANEL = (10, 14, 20, 212)
HAIR = (148, 163, 184, 65)

SLOTS = [
    (1, "SLEDGE", "MELEE"),
    (2, "DRILL", "REPAIR"),
    (3, "BARRICADE", "15S | 0kW"),
    (4, "FLOODLIGHT", "12S 3C | -6kW"),
    (5, "CONVEYOR", "14S 3C | -4kW"),
    (6, "FABRICATOR", "24S 8C | -12kW"),
    (7, "ARC TURRET", "28S 10C | -14kW"),
    (8, "AUX GEN", "32S 8C | +40kW"),
]


def load_font(path, size):
    try:
        return ImageFont.truetype(path, size)
    except Exception:
        return ImageFont.load_default()


F_HERO = load_font(FONT_COND, 92)
F_SUB = load_font(FONT_COND, 44)
F_H2 = load_font(FONT_DISP, 22)
F_MD = load_font(FONT_DISP, 16)
F_SM = load_font(FONT_DISP, 13)
F_XS = load_font(FONT_DISP, 11)
F_MONO_MD = load_font(FONT_MONO, 13)
F_MONO_SM = load_font(FONT_MONO, 11)
F_MONO_XS = load_font(FONT_MONO, 10)


def draw_panel(draw: ImageDraw.ImageDraw, box, bracket=CYAN, fill=PANEL, b_len=10):
    x0, y0, x1, y1 = box
    draw.rectangle(box, fill=fill, outline=HAIR, width=1)
    # 1px corner brackets
    draw.line([(x0, y0), (x0 + b_len, y0)], fill=bracket, width=2)
    draw.line([(x0, y0), (x0, y0 + b_len)], fill=bracket, width=2)
    draw.line([(x1 - b_len, y0), (x1, y0)], fill=bracket, width=2)
    draw.line([(x1, y0), (x1, y0 + b_len)], fill=bracket, width=2)
    draw.line([(x0, y1), (x0 + b_len, y1)], fill=bracket, width=2)
    draw.line([(x0, y1 - b_len), (x0, y1)], fill=bracket, width=2)
    draw.line([(x1 - b_len, y1), (x1, y1)], fill=bracket, width=2)
    draw.line([(x1, y1 - b_len), (x1, y1)], fill=bracket, width=2)


def draw_bar(draw, x, y, w, h, ratio, color):
    r = max(0.0, min(1.0, ratio))
    draw.rectangle((x, y, x + w, y + h), fill=(148, 163, 184, 52))
    if r > 0.005:
        draw.rectangle((x, y, x + int(w * r), y + h), fill=color)


def draw_title_overlay(img: Image.Image, draw: ImageDraw.ImageDraw, backend: str):
    # Subtle left gradient scrim
    scrim = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    sd = ImageDraw.Draw(scrim)
    for x in range(0, 740, 4):
        alpha = int(218 * max(0.0, 1.0 - (x / 740.0) ** 1.35))
        sd.rectangle((x, 0, x + 4, H), fill=(8, 12, 18, alpha))
    img.alpha_composite(scrim)

    x0 = 64
    draw.text((x0, 118), "SURVIVE", font=F_HERO, fill=TEXT)
    draw.text((x0, 206), "// SHIFT ZERO", font=F_SUB, fill=AMBER)
    draw.text(
        (x0, 266),
        "AUTOMATE. POWER THE GRID. OUTLAST THE ROGUE FLOOR.",
        font=F_MD,
        fill=TEXT,
    )

    # Amber CTA button
    draw.rectangle((x0, 310, x0 + 286, 362), fill=AMBER)
    draw.text((x0 + 36, 326), "ENTER FACTORY FLOOR", font=F_H2, fill=(10, 14, 20, 255))

    # Controls grid
    ctrls = [
        ("WASD", "Move"), ("Shift", "Sprint"), ("F", "Flashlight"),
        ("E", "Interact"), ("LMB", "Attack / Build"), ("R", "Rotate Build"),
        ("Q", "Medkit"), ("1-8", "Tools / Build"), ("M", "Mute"),
    ]
    for idx, (k, label) in enumerate(ctrls):
        col = idx % 3
        row = idx // 3
        cx = x0 + col * 185
        cy = 398 + row * 34
        draw.rectangle((cx, cy, cx + 48, cy + 24), fill=(15, 23, 34, 220), outline=HAIR, width=1)
        draw.text((cx + 8, cy + 5), k, font=F_MONO_SM, fill=TEXT)
        draw.text((cx + 56, cy + 5), label, font=F_SM, fill=MUTED)

    # Bottom attribution pill
    draw_panel(draw, (x0, 526, x0 + 530, 566), bracket=CYAN, fill=(10, 14, 20, 220))
    clean_backend = backend.replace("·", "/").upper()
    draw.text(
        (x0 + 14, 539),
        f"RUST + {clean_backend}  |  26 NVIDIA SIMREADY ASSETS (CC-BY-4.0)",
        font=F_MONO_SM,
        fill=CYAN,
    )


def draw_outro_overlay(img: Image.Image, draw: ImageDraw.ImageDraw, backend: str):
    scrim = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    sd = ImageDraw.Draw(scrim)
    for y in range(440, H, 4):
        alpha = int(225 * ((y - 440) / float(H - 440)))
        sd.rectangle((0, y, W, y + 4), fill=(8, 12, 18, alpha))
    img.alpha_composite(scrim)

    box = (W // 2 - 360, 486, W // 2 + 360, 668)
    draw_panel(draw, box, bracket=AMBER, fill=(10, 14, 20, 232))
    draw.text((box[0] + 28, box[1] + 20), "SURVIVE // SHIFT ZERO", font=F_SUB, fill=TEXT)
    clean_backend = backend.replace("·", "/")
    draw.text(
        (box[0] + 28, box[1] + 74),
        f"PURE RUST + WEBGPU ({clean_backend})  |  CAPTURED WEB UI  |  ZERO NODE/VITE",
        font=F_MONO_MD,
        fill=CYAN,
    )
    draw.text(
        (box[0] + 28, box[1] + 104),
        "26 Real NVIDIA SimReady 3D Industrial Assets (CC-BY-4.0)  |  Procedural Rust Audio",
        font=F_MD,
        fill=MUTED,
    )
    draw.rectangle((box[0] + 28, box[1] + 136, box[0] + 260, box[1] + 166), fill=AMBER)
    draw.text((box[0] + 44, box[1] + 144), "cargo run --release", font=F_MONO_MD, fill=(10, 14, 20, 255))


def draw_radar(draw: ImageDraw.ImageDraw, hud: dict):
    rx, ry, rs = 18, 86, 134
    draw_panel(draw, (rx, ry, rx + rs, ry + rs), bracket=(180, 195, 210, 180))
    cx = rx + rs / 2.0
    cy = ry + rs / 2.0
    # Grid crosshairs
    draw.line([(rx + 6, cy), (rx + rs - 6, cy)], fill=(148, 163, 184, 40), width=1)
    draw.line([(cx, ry + 6), (cx, ry + rs - 6)], fill=(148, 163, 184, 40), width=1)
    draw.ellipse((cx - 42, cy - 42, cx + 42, cy + 42), outline=(148, 163, 184, 38), width=1)

    px = hud.get("playerX", 0.0)
    pz = hud.get("playerZ", 0.0)
    yaw = hud.get("playerYaw", 0.0)
    cos_y = math.cos(yaw)
    sin_y = math.sin(yaw)
    scale = (rs * 0.44) / 28.0

    # North indicator
    nx = (-sin_y) * (rs * 0.42)
    ny = (-cos_y) * (rs * 0.42)
    draw.text((cx + nx - 4, cy + ny - 6), "N", font=F_MONO_XS, fill=AMBER)

    for b in hud.get("radarBlips", []):
        dx = b["x"] - px
        dz = b["z"] - pz
        # Rotate into player-forward-up frame (yaw 0 faces -Z)
        lx = dx * cos_y - dz * sin_y
        lz = dx * sin_y + dz * cos_y
        bx = cx + lx * scale
        by = cy + lz * scale
        bx = max(rx + 6, min(rx + rs - 6, bx))
        by = max(ry + 6, min(ry + rs - 6, by))
        bt = b["type"]
        if bt == "heavy":
            draw.ellipse((bx - 4, by - 4, bx + 4, by + 4), fill=RED)
        elif bt == "enemy":
            draw.ellipse((bx - 3, by - 3, bx + 3, by + 3), fill=(255, 80, 90, 255))
        elif bt == "turret":
            draw.rectangle((bx - 3, by - 3, bx + 3, by + 3), fill=CYAN)
        elif bt == "generator":
            draw.rectangle((bx - 3, by - 3, bx + 3, by + 3), fill=GREEN)
        elif bt == "dock":
            draw.rectangle((bx - 3, by - 3, bx + 3, by + 3), outline=AMBER, width=1)
        else:
            draw.ellipse((bx - 1.5, by - 1.5, bx + 1.5, by + 1.5), fill=(203, 213, 225, 180))

    # Player arrow (pointing up)
    draw.polygon([(cx, cy - 6), (cx - 4, cy + 5), (cx + 4, cy + 5)], fill=CYAN)


def draw_gameplay_hud(img: Image.Image, draw: ImageDraw.ImageDraw, rec: dict):
    hud = rec["hud"]
    t = rec["t"]
    shift = hud["shift"]
    power = hud["power"]
    res = hud["resources"]

    # Top-Left: Shift & Zone
    phase = shift["phase"]
    is_wave = phase == "wave"
    tone = RED if is_wave else CYAN
    draw_panel(draw, (18, 16, 268, 74), bracket=tone)
    if is_wave:
        hdr = f"SHIFT {shift['shiftNumber']}/{shift['maxShifts']}  |  LOCKDOWN ({shift['enemiesRemaining']} HOSTILES)"
    else:
        secs = int(max(0, shift["phaseTimer"]))
        hdr = f"SHIFT {shift['shiftNumber']}/{shift['maxShifts']}  |  PREP 0:{secs:02d}"
    draw.text((28, 24), hdr, font=F_SM, fill=tone)
    draw.text((28, 46), hud["zoneName"].upper(), font=F_SM, fill=MUTED)
    draw_radar(draw, hud)

    # Top-Center: Extraction Beacon + Grid kW + Toast
    bx0, bx1 = W // 2 - 185, W // 2 + 185
    draw.rectangle((bx0, 16, bx1, 56), fill=PANEL, outline=HAIR, width=1)
    bchg = int(round(shift["beaconCharge"]))
    draw.text((W // 2 - 82, 22), f"EXTRACTION BEACON  {bchg}%", font=F_SM, fill=TEXT)
    draw_bar(draw, bx0 + 14, 43, bx1 - bx0 - 28, 5, shift["beaconCharge"] / 100.0, AMBER)

    if power["breakerTripped"]:
        pill_txt = "BREAKER TRIPPED — RESET AT PANEL!"
        pill_fill = (153, 27, 27, 235) if int(t * 4) % 2 == 0 else (69, 10, 10, 235)
        pill_fg = (255, 255, 255, 255)
        pill_out = RED
    elif not power["gridOnline"]:
        pill_txt = "GRID OFFLINE — REFUEL GENERATOR"
        pill_fill = (120, 20, 20, 230)
        pill_fg = RED_SOFT
        pill_out = RED
    else:
        pill_txt = f"GRID ONLINE  +{power['generatedKw']} / {power['consumedKw']} kW"
        pill_fill = PANEL
        pill_fg = GREEN
        pill_out = (74, 222, 128, 140)
    pw = len(pill_txt) * 7 + 26
    draw.rectangle((W // 2 - pw // 2, 62, W // 2 + pw // 2, 86), fill=pill_fill, outline=pill_out, width=1)
    draw.text((W // 2 - pw // 2 + 13, 68), pill_txt, font=F_MONO_SM, fill=pill_fg)

    toast = hud.get("toast")
    if toast:
        ttxt = toast["text"].upper()
        tk = toast["kind"]
        tc = RED if tk == "danger" else AMBER if tk == "warn" else GREEN if tk == "good" else CYAN
        tw = min(520, len(ttxt) * 7 + 34)
        draw.rectangle((W // 2 - tw // 2, 94, W // 2 + tw // 2, 122), fill=PANEL)
        draw.line([(W // 2 - tw // 2, 122), (W // 2 + tw // 2, 122)], fill=tc, width=2)
        draw.text((W // 2 - tw // 2 + 16, 101), ttxt[:68], font=F_SM, fill=TEXT)

    # Top-Right: FPS / Backend Pill + Live NVIDIA SimReady Telemetry Scanner
    btxt = f"{hud['fps']} FPS | {hud['backend'].replace('·', '/').upper()}"
    bw = len(btxt) * 7 + 20
    draw.rectangle((W - 18 - bw, 16, W - 18, 42), fill=PANEL, outline=HAIR, width=1)
    draw.text((W - 18 - bw + 10, 23), btxt, font=F_MONO_SM, fill=CYAN)

    scanned = hud.get("scanned")
    if scanned:
        sx0, sy0, sx1, sy1 = W - 306, 52, W - 18, 208
        draw_panel(draw, (sx0, sy0, sx1, sy1), bracket=CYAN)
        draw.text((sx0 + 12, sy0 + 10), "NVIDIA SIMREADY", font=F_XS, fill=MUTED)
        draw.text((sx1 - 44, sy0 + 10), "LIVE", font=F_MONO_XS, fill=CYAN)
        draw.text((sx0 + 12, sy0 + 28), scanned["label"][:28], font=F_MD, fill=TEXT)
        draw.text((sx0 + 12, sy0 + 50), scanned["simreadyId"][:38], font=F_MONO_XS, fill=CYAN)
        draw.line([(sx0 + 12, sy0 + 68), (sx1 - 12, sy0 + 68)], fill=HAIR, width=1)
        draw.text((sx0 + 12, sy0 + 76), "Material", font=F_XS, fill=MUTED)
        draw.text((sx1 - 110, sy0 + 76), str(scanned["material"]), font=F_MONO_SM, fill=TEXT)
        draw.text((sx0 + 12, sy0 + 96), "Mass", font=F_XS, fill=MUTED)
        draw.text((sx1 - 110, sy0 + 96), f"{scanned['massKg']:.1f} kg", font=F_MONO_SM, fill=TEXT)
        dims = scanned["dimensions"]
        draw.text((sx0 + 12, sy0 + 116), "W×H×D", font=F_XS, fill=MUTED)
        draw.text((sx1 - 150, sy0 + 116), f"{dims[0]:.2f}×{dims[1]:.2f}×{dims[2]:.2f} m", font=F_MONO_XS, fill=TEXT)
        if scanned.get("hp") is not None and scanned.get("maxHp"):
            draw.text((sx0 + 12, sy0 + 138), f"HP  {scanned['hp']}/{scanned['maxHp']}", font=F_MONO_XS, fill=GREEN)
            draw_bar(draw, sx0 + 12, sy0 + 156, sx1 - sx0 - 24, 6, scanned["hp"] / float(scanned["maxHp"]), GREEN)

    # Center crosshair + interact prompt
    cx, cy = W // 2, H // 2
    draw.line([(cx - 8, cy), (cx - 3, cy)], fill=AMBER, width=2)
    draw.line([(cx + 3, cy), (cx + 8, cy)], fill=AMBER, width=2)
    draw.line([(cx, cy - 8), (cx, cy - 3)], fill=AMBER, width=2)
    draw.line([(cx, cy + 3), (cx, cy + 8)], fill=AMBER, width=2)
    if scanned and scanned.get("prompt"):
        ptxt = scanned["prompt"]
        pw2 = len(ptxt) * 8 + 26
        draw.rectangle((cx - pw2 // 2, cy + 20, cx + pw2 // 2, cy + 48), fill=(10, 14, 20, 224), outline=AMBER, width=1)
        draw.text((cx - pw2 // 2 + 13, cy + 27), ptxt, font=F_SM, fill=TEXT)

    # Bottom-Left: Vitals + Resources
    vx0, vy0, vx1, vy1 = 18, H - 152, 272, H - 18
    draw_panel(draw, (vx0, vy0, vx1, vy1), bracket=(180, 195, 210, 180))
    bars = [
        ("HP", hud["hp"], hud["maxHp"], GREEN),
        ("STAMINA", hud["stamina"], hud["maxStamina"], CYAN),
        ("GEN FUEL", int(round(power["fuel"])), int(round(power["maxFuel"])), AMBER),
        ("LIGHT", hud["flashlightBattery"], 100, (226, 232, 240, 255) if hud["flashlightOn"] else MUTED),
    ]
    for i, (lbl, val, mx, col) in enumerate(bars):
        by = vy0 + 10 + i * 21
        draw.text((vx0 + 10, by), lbl, font=F_XS, fill=MUTED)
        draw_bar(draw, vx0 + 74, by + 3, 130, 7, val / max(1.0, float(mx)), col)
        vstr = "OFF" if (lbl == "LIGHT" and not hud["flashlightOn"]) else f"{val}"
        draw.text((vx0 + 212, by), vstr, font=F_MONO_XS, fill=TEXT)
    draw.line([(vx0 + 10, vy0 + 96), (vx1 - 10, vy0 + 96)], fill=HAIR, width=1)
    r_items = [
        ("SCR", res["scrap"]),
        ("CIR", res["circuits"]),
        ("FUEL", res["fuelCans"]),
        ("BAT", res["batteries"]),
        ("MED", res["medkits"]),
    ]
    for i, (rl, rv) in enumerate(r_items):
        rx_i = vx0 + 10 + i * 49
        draw.text((rx_i, vy0 + 102), str(rv), font=F_MONO_MD, fill=TEXT)
        draw.text((rx_i, vy0 + 118), rl, font=F_XS, fill=MUTED)

    # Bottom-Center: 8-slot Hotbar
    active = hud["activeSlot"]
    slot_w, slot_h, gap = 90, 62, 6
    total_w = 8 * slot_w + 7 * gap
    hx0 = (W - total_w) // 2 + 122
    hy0 = H - 18 - slot_h
    for idx, (num, name, detail) in enumerate(SLOTS):
        sx = hx0 + idx * (slot_w + gap)
        is_act = num == active
        fill_c = (44, 30, 10, 238) if is_act else PANEL
        out_c = AMBER if is_act else HAIR
        draw.rectangle((sx, hy0, sx + slot_w, hy0 + slot_h), fill=fill_c, outline=out_c, width=2 if is_act else 1)
        draw.text((sx + 6, hy0 + 4), str(num), font=F_MONO_XS, fill=AMBER if is_act else MUTED)
        draw.text((sx + 6, hy0 + 22), name, font=F_XS, fill=AMBER if is_act else TEXT)
        draw.text((sx + 6, hy0 + 42), detail, font=F_MONO_XS, fill=CYAN if "-kW" not in detail else MUTED)

    # Crisp How-To-Play Demo Chapter Callout Banner sitting cleanly above hotbar
    ch = rec["chapter"].replace("·", "—")
    cap = rec["caption"].replace("·", "|")
    bar_x0, bar_x1 = 290, W - 26
    bar_y0, bar_y1 = hy0 - 52, hy0 - 10
    draw.rectangle((bar_x0, bar_y0, bar_x1, bar_y1), fill=(8, 12, 18, 228), outline=AMBER, width=1)
    draw.rectangle((bar_x0, bar_y0, bar_x0 + 5, bar_y1), fill=AMBER)
    draw.text((bar_x0 + 16, bar_y0 + 6), ch, font=F_SM, fill=AMBER)
    draw.text((bar_x0 + 16, bar_y0 + 23), cap, font=F_SM, fill=TEXT)


def main():
    if len(sys.argv) < 3:
        print("usage: composite_demo.py <demo_dir> <out_mp4>")
        sys.exit(1)
    demo_dir = pathlib.Path(sys.argv[1])
    out_mp4 = pathlib.Path(sys.argv[2])
    out_mp4.parent.mkdir(parents=True, exist_ok=True)

    raw_mp4 = demo_dir / "raw_3d.mp4"
    wav_path = demo_dir / "demo_audio.wav"
    jsonl_path = demo_dir / "hud_frames.jsonl"

    records = [json.loads(line) for line in jsonl_path.read_text().splitlines() if line.strip()]
    print(f"Compositing {len(records)} HUD frames over {raw_mp4} + {wav_path} -> {out_mp4}")

    cmd = [
        "ffmpeg", "-y",
        "-i", str(raw_mp4),
        "-f", "rawvideo", "-pix_fmt", "rgba", "-s", f"{W}x{H}", "-r", "30", "-i", "pipe:0",
        "-i", str(wav_path),
        "-filter_complex", "[0:v][1:v]overlay=0:0:format=auto[v]",
        "-map", "[v]", "-map", "2:a",
        "-c:v", "libx264", "-preset", "medium", "-crf", "19", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-b:a", "192k",
        "-movflags", "+faststart",
        "-shortest",
        str(out_mp4),
    ]
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    assert proc.stdin is not None

    for i, rec in enumerate(records):
        overlay = Image.new("RGBA", (W, H), (0, 0, 0, 0))
        draw = ImageDraw.Draw(overlay)
        hud = rec["hud"]
        if hud["mode"] == "title":
            draw_title_overlay(overlay, draw, hud["backend"])
        elif rec.get("outro"):
            draw_outro_overlay(overlay, draw, hud["backend"])
        else:
            draw_gameplay_hud(overlay, draw, rec)
        proc.stdin.write(overlay.tobytes())
        if i % 200 == 0:
            print(f"  composited {i}/{len(records)}")

    proc.stdin.close()
    stderr = proc.stderr.read().decode(errors="ignore") if proc.stderr else ""
    rc = proc.wait()
    if rc != 0:
        print("ffmpeg failed:", stderr[-800:], file=sys.stderr)
        sys.exit(rc)
    print(f"DONE -> {out_mp4} ({out_mp4.stat().st_size / (1024*1024):.2f} MB)")


if __name__ == "__main__":
    main()
