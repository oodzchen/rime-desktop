#!/usr/bin/env python3
"""Generate GitHub Release notes for Rime Desktop.

Priority:
1. Extract the matching version section from CHANGELOG.md if present.
2. Otherwise, automatically group Git commits since the previous v* tag by
   Conventional Commits type so every CI release always has a clear changelog.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
from pathlib import Path


COMMIT_CATEGORIES: list[tuple[str, set[str]]] = [
    ("✨ 新功能", {"feat"}),
    ("🐛 问题修复", {"fix"}),
    ("💄 界面与优化", {"perf", "refactor", "style"}),
    ("📝 文档", {"docs"}),
    ("🔧 构建与维护", {"ci", "build", "chore", "test"}),
]
OTHER_CATEGORY = "📦 其他变更"

CONVENTIONAL_RE = re.compile(
    r"^(?P<type>[a-zA-Z]+)(?:\((?P<scope>[^)]+)\))?(?P<breaking>!)?:\s*(?P<desc>.+)$"
)


def run_git(args: list[str]) -> str:
    proc = subprocess.run(
        ["git", *args],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        return ""
    return proc.stdout.strip()


def detect_repo(explicit_repo: str) -> str:
    if explicit_repo:
        return explicit_repo
    env_repo = os.environ.get("GITHUB_REPOSITORY", "").strip()
    if env_repo:
        return env_repo
    remote = run_git(["remote", "get-url", "origin"])
    match = re.search(r"github\.com[:/](?P<repo>[^/]+/[^/.]+?)(?:\.git)?$", remote)
    return match.group("repo") if match else ""


def find_previous_tag(current_tag: str) -> str:
    # Prefer tags reachable from current_tag so branch/tag ancestry is respected.
    tags_raw = run_git(["tag", "--merged", current_tag, "--list", "v*", "--sort=-v:refname"])
    if not tags_raw:
        tags_raw = run_git(["tag", "--list", "v*", "--sort=-v:refname"])
    for tag in tags_raw.splitlines():
        tag = tag.strip()
        if tag and tag != current_tag:
            return tag
    return ""


def extract_changelog_section(changelog_path: Path, tag: str) -> str:
    if not changelog_path.is_file():
        return ""
    version = tag.lstrip("vV")
    if not version:
        return ""

    heading_re = re.compile(
        rf"^##\s+\[?v?{re.escape(version)}\]?(?:\s|$|[-–—(])",
        re.IGNORECASE,
    )
    lines = changelog_path.read_text(encoding="utf-8").splitlines()
    collecting = False
    section: list[str] = []

    for line in lines:
        if line.startswith("## "):
            if collecting:
                break
            if heading_re.match(line):
                collecting = True
                continue
        elif collecting:
            if line.startswith("### "):
                section.append("#" + line)
            else:
                section.append(line)

    return "\n".join(section).strip()


def collect_commits(current_tag: str, prev_tag: str) -> list[tuple[str, str, str]]:
    rev_range = f"{prev_tag}..{current_tag}" if prev_tag else current_tag
    raw = run_git(["log", "--no-merges", "--pretty=format:%H%x1f%h%x1f%s", rev_range])
    commits: list[tuple[str, str, str]] = []
    for line in raw.splitlines():
        parts = line.split("\x1f")
        if len(parts) == 3:
            commits.append((parts[0], parts[1], parts[2].strip()))
    return commits


def format_commit_list(commits: list[tuple[str, str, str]], repo: str) -> str:
    grouped: dict[str, list[str]] = {title: [] for title, _ in COMMIT_CATEGORIES}
    grouped[OTHER_CATEGORY] = []

    for full_sha, short_sha, subject in commits:
        sha_ref = (
            f"[`{short_sha}`](https://github.com/{repo}/commit/{full_sha})"
            if repo
            else f"`{short_sha}`"
        )
        m = CONVENTIONAL_RE.match(subject)
        if m:
            ctype = m.group("type").lower()
            scope = m.group("scope")
            breaking = m.group("breaking")
            desc = m.group("desc").strip()
            prefix = f"**{scope}**: " if scope else ""
            if breaking:
                prefix = f"**[BREAKING]** {prefix}"
            item = f"- {prefix}{desc} ({sha_ref})"
            target = OTHER_CATEGORY
            for title, types in COMMIT_CATEGORIES:
                if ctype in types:
                    target = title
                    break
            grouped[target].append(item)
        else:
            grouped[OTHER_CATEGORY].append(f"- {subject} ({sha_ref})")

    blocks: list[str] = []
    for title in [*[t for t, _ in COMMIT_CATEGORIES], OTHER_CATEGORY]:
        items = grouped[title]
        if items:
            blocks.append(f"#### {title}\n\n" + "\n".join(items))
    return "\n\n".join(blocks)


def build_release_notes(tag: str, repo: str, changelog_path: Path) -> str:
    prev_tag = find_previous_tag(tag)
    curated = extract_changelog_section(changelog_path, tag)
    commits = collect_commits(tag, prev_tag)
    commit_md = format_commit_list(commits, repo)

    parts: list[str] = [f"## 裘钟 · Rime Desktop {tag}", "### 更新日志"]

    if curated:
        parts.append(curated)
        if commits:
            range_label = f"{prev_tag}...{tag}" if prev_tag else tag
            parts.append(
                f"<details>\n"
                f"<summary>查看提交记录（{range_label}，共 {len(commits)} 条）</summary>\n\n"
                f"{commit_md}\n\n"
                f"</details>"
            )
    elif commit_md:
        parts.append(commit_md)
    else:
        parts.append("- 本次发布无新增代码提交。")

    if prev_tag and repo:
        parts.append(
            f"**完整变更对比**：https://github.com/{repo}/compare/{prev_tag}...{tag}"
        )

    download_guide = f"""### 下载说明

- **Linux (`x86_64` / `aarch64`)**
  - Debian / Ubuntu / Deepin：`rime-desktop_*_amd64.deb` / `arm64.deb`
  - Fedora / RHEL / openSUSE：`rime-desktop-*-1.x86_64.rpm` / `aarch64.rpm`
  - 通用免安装压缩包：`rime-desktop-{tag}-linux-*.tar.gz`（内含 `install.sh`）
- **Windows (`x86_64` / `aarch64`)**
  - 绿色便携版：`rime-desktop-{tag}-windows-*.zip`，解压运行 `rime-desktop.exe`
- **macOS（Universal 通用版：Apple Silicon 与 Intel 通用）**
  - 免安装便携版：`rime-desktop-{tag}-macos-universal.zip`（解压后直接双击 `RimeDesktop.app` 运行）
  - 磁盘镜像：`rime-desktop-{tag}-macos-universal.dmg`（拖入「应用程序」文件夹即可）
  - 注：安装包暂未进行 Apple 官方公证，首次打开若提示无法验证开发者，请在终端执行：
    `xattr -dr com.apple.quarantine "/Applications/RimeDesktop.app"`（便携版请替换为解压后的 `RimeDesktop.app` 路径）
- **校验文件**：可下载 `SHA256SUMS.txt` 校验各安装包完整性。"""

    parts.append(download_guide)
    return "\n\n".join(parts).strip() + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate GitHub Release notes.")
    parser.add_argument("--tag", required=True, help="Release tag name (e.g. v0.6.3)")
    parser.add_argument("--repo", default="", help="GitHub repository (owner/name)")
    parser.add_argument("--changelog", default="CHANGELOG.md", help="Path to CHANGELOG.md")
    parser.add_argument("--output", default="", help="Write release notes to file")
    args = parser.parse_args()

    repo = detect_repo(args.repo)
    notes = build_release_notes(args.tag, repo, Path(args.changelog))

    if args.output:
        out_path = Path(args.output)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(notes, encoding="utf-8")
    else:
        sys.stdout.write(notes)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
