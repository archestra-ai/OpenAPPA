"""The appa-guide skill text one host loads, read from a git ref or a checkout.

Claude Code: appa-runtime/src/init/skill.rs joins SKILL.md, references/core.md
and references/claude-code.md with a blank line and installs that one file.
kagent and OpenCode load the same three parts, the router first. Archestra
copies core.md alone (.github/scripts/appa-archestra-update.py).
"""

from __future__ import annotations

import subprocess
from dataclasses import dataclass
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[4]
GUIDE = "integrations/appa-guide"

HOSTS: dict[str, tuple[str, ...]] = {
    "claude-code": ("SKILL.md", "references/core.md", "references/claude-code.md"),
    "kagent": ("SKILL.md", "references/core.md", "references/kagent.md"),
    "opencode": ("SKILL.md", "references/core.md", "references/opencode.md"),
    "archestra": ("references/core.md",),
}


class SkillError(Exception):
    pass


@dataclass(frozen=True)
class Version:
    """A skill version: a directory holding a checkout, or a git ref of this repository."""

    label: str
    spec: str
    directory: Path | None
    commit: str | None

    @classmethod
    def resolve(cls, label: str, spec: str) -> Version:
        path = Path(spec).expanduser()
        if path.is_dir():
            if not (path / GUIDE / "SKILL.md").is_file():
                raise SkillError(f"{spec}: no {GUIDE}/SKILL.md in this directory")
            return cls(label, spec, path.resolve(), None)
        commit = _git("rev-parse", "--verify", "--quiet", f"{spec}^{{commit}}")
        if commit is None:
            raise SkillError(f"{spec}: neither a directory nor a git ref of {REPO_ROOT}")
        return cls(label, spec, None, commit)

    def read(self, relative: str) -> str:
        if self.directory is not None:
            path = self.directory / GUIDE / relative
            if not path.is_file():
                raise SkillError(f"{self.spec}: missing {GUIDE}/{relative}")
            return path.read_text(encoding="utf-8")
        text = _git("show", f"{self.commit}:{GUIDE}/{relative}", strip=False)
        if text is None:
            raise SkillError(f"{self.spec}: missing {GUIDE}/{relative}")
        return text

    def skill_text(self, host: str) -> str:
        return "\n\n".join(self.read(part) for part in HOSTS[host])


def _git(*args: str, strip: bool = True) -> str | None:
    done = subprocess.run(["git", "-C", str(REPO_ROOT), *args], capture_output=True, text=True, check=False)
    if done.returncode != 0:
        return None
    return done.stdout.strip() if strip else done.stdout
