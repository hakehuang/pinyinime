# Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
# author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
# SPDX-License-Identifier: Apache-2.0
# Licensed under the Apache License, Version 2.0. See the LICENSE file.

"""Render the PinyinIME architecture diagram (docs/architecture.png).

Usage: python docs/make_architecture.py
Requires: matplotlib, and Microsoft YaHei (C:/Windows/Fonts/msyh.ttc).
"""
import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.patches import FancyBboxPatch
from matplotlib import font_manager as fm

OUT = "architecture.png"
FONT = r"C:/Windows/Fonts/msyh.ttc"
fm.fontManager.addfont(FONT)
plt.rcParams["font.family"] = "Microsoft YaHei"
plt.rcParams["axes.unicode_minus"] = False

C_BLUE = "#E8F0FE"   # offline build
C_INPUT = "#FDEBD0"  # input layer
C_ALGO = "#FDF2CC"   # algorithm layer
C_UI = "#D5F5E3"     # UI / output
C_DATA = "#FADBD8"   # user model / learning
C_SEC = "#E8DAEF"    # security / signing

fig, ax = plt.subplots(figsize=(13.5, 10), dpi=200)
ax.set_xlim(0, 100)
ax.set_ylim(0, 112)
ax.axis("off")


def box(x0, y0, x1, y1, text, fc, fs=10.5, lw=1.1):
    ax.add_patch(
        FancyBboxPatch(
            (x0, y0), x1 - x0, y1 - y0,
            boxstyle="round,pad=0.35,rounding_size=1.0",
            facecolor=fc, edgecolor="#333333", linewidth=lw,
        )
    )
    ax.text((x0 + x1) / 2, (y0 + y1) / 2, text,
            ha="center", va="center", fontsize=fs, color="#111111", linespacing=1.35)


def arrow(x0, y0, x1, y1, label=None, ls="-", color="#333333", rad=0.0):
    conn = f"arc3,rad={rad}" if rad else None
    ax.annotate(
        "", xy=(x1, y1), xytext=(x0, y0),
        arrowprops=dict(arrowstyle="-|>", color=color, lw=1.4, linestyle=ls,
                        connectionstyle=conn),
    )
    if label:
        ax.text((x0 + x1) / 2, (y0 + y1) / 2, label,
                ha="center", va="center", fontsize=8, color="#444444",
                bbox=dict(fc="white", ec="none", pad=0.8))


def header(x0, x1, y, text):
    ax.text((x0 + x1) / 2, y, text, ha="center", va="center",
            fontsize=11, color="#555555", fontweight="bold")


ax.text(50, 108.5, "PinyinIME 架构与算法流程", ha="center", va="center",
        fontsize=16, fontweight="bold", color="#1a1a1a")

# ---- left column: offline build ----
header(2, 26, 101, "离线词库构建")
box(3, 84, 27, 97, "词表 + 语料\njieba / THUOCL / wordfreq\nOpenSubtitles / 人民日报", C_BLUE)
box(3, 66, 27, 80, "build_dict.py\n拼音标注 · 模糊展开\nbigram 统计", C_BLUE)
box(3, 48, 27, 62, "dict + data\npinyin.bin\n(音节前缀树 CSR)", C_BLUE)
arrow(15, 84, 15, 80)
arrow(15, 66, 15, 62)

# ---- center column: runtime pipeline ----
header(34, 66, 101, "运行时管线（engine + win 前端）")
box(34, 84, 66, 97, "键盘钩子\nWH_KEYBOARD_LL\n中英状态机", C_INPUT)
box(34, 66, 66, 80, "音节前缀树 CSR 查询\n(max_freq 剪枝)", C_ALGO)
box(34, 48, 66, 62, "词格 + Viterbi MAP 解码\n(λ 插值 bigram · 束剪枝)", C_ALGO)
box(34, 30, 66, 44, "模糊音 + 纠错\n(编辑距离 + QWERTY 邻接)", C_ALGO)
box(34, 12, 66, 26, "候选窗\n(置顶 · 拖动 · 跟随光标)", C_UI)
box(34, 0, 66, 8, "SendInput(Unicode) 上屏 → 目标应用", C_UI)
arrow(50, 84, 50, 80)
arrow(50, 66, 50, 62)
arrow(50, 48, 50, 44)
arrow(50, 30, 50, 26)
arrow(50, 12, 50, 8)

# ---- right column: data / security ----
header(72, 98, 101, "数据 / 安全")
box(72, 84, 98, 97, "debug.log\n(脱敏 · 密码框不记)", C_SEC)
box(72, 66, 98, 80, "Authenticode 签名\n(自签名 / CA)", C_SEC)
box(72, 42, 98, 56, "MoE 门控\n在线成对学习", C_DATA)
box(72, 24, 98, 38, "user.db\n(DPAPI 加密 · 回滚)", C_DATA)

# ---- cross links ----
arrow(27, 55, 34, 72, label="加载词库")              # dict bin -> CSR query
arrow(72, 42, 72, 38)                                # MoE -> user.db (回写)
arrow(72, 49, 66, 55, label="重排信号", ls="--", rad=-0.12)  # MoE -> Viterbi
arrow(66, 4, 72, 46, label="选词反馈", rad=-0.22)     # 上屏 -> MoE

fig.savefig(OUT, bbox_inches="tight", facecolor="white")
print("wrote", OUT)
