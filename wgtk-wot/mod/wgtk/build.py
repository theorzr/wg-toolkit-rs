#!/usr/bin/env python3
"""Build the client mod `wgtk_<version>.wotmod` into `build/`: its scripts, `src/**.py`,
compiled by Python 2.7, which the client runs, and its resources, `res/**`, in a zip
without compression, as the client reads mods.

    python3 wgtk-wot/mod/wgtk/build.py [--install <game folder>]

With `--install`, the mod is copied into the game's `mods/<version>` folder, its version
read from the game's `version.xml`, in place of its other versions there and of the mods
it replaces, see `REPLACES`. Python 2.7 runs as `micromamba run -n py27 python`, or as
the `WGTK_PY27` variable says.
"""

import argparse
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

# The mod, as its `meta.xml` has it.
MOD_ID = 'wgtk'
VERSION = '0.9.0'
DESCRIPTION = "wgtk for the client, for wgtk-wot's servers: ours in the login screen, logged into by name, their debug drawing in battle, friends in a battle shown as busy, those that have yet to accept as such, and friend requests notified."
# The ids of the mods this one replaces, which the game would load besides it.
REPLACES = ('wgtk_servers', 'wgtk_debug')
# The mod's folder, holding `src` and `res`.
HERE = Path(__file__).resolve().parent
# Where the client loads mods' scripts from, in a mod's `res`.
SCRIPTS_DIR = 'res/scripts/client/gui/mods'


def main() -> None:
    """Build the mod, and install it if asked."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--install', type=Path, metavar='GAME_DIR', help="copy the mod into the game's mods folder")
    args = parser.parse_args()

    wotmod = build()
    print(f'Built {wotmod}')
    if args.install is not None:
        install(wotmod, args.install)


def build() -> Path:
    """Build the mod into its `build` folder, its path."""
    out_dir = HERE / 'build'
    out_dir.mkdir(parents=True, exist_ok=True)
    wotmod = out_dir / f'{MOD_ID}_{VERSION}.wotmod'
    with tempfile.TemporaryDirectory() as tmp:

        # The scripts, the mod's own `mod_*` and its package.
        files = {}
        for source in sorted((HERE / 'src').rglob('*.py')):
            name = source.relative_to(HERE / 'src').with_suffix('.pyc').as_posix()
            compiled = Path(tmp) / name
            compile_script(source, compiled, name[:-1])
            files[f'{SCRIPTS_DIR}/{name}'] = compiled
        # Its resources.
        for resource in sorted((HERE / 'res').rglob('*')):
            if resource.is_file():
                files['res/' + resource.relative_to(HERE / 'res').as_posix()] = resource

        # The client wants every folder listed, and nothing compressed.
        with zipfile.ZipFile(wotmod, 'w', zipfile.ZIP_STORED) as archive:
            archive.writestr('meta.xml', meta_xml())
            folders = sorted({'/'.join(name.split('/')[:depth]) + '/' for name in files for depth in range(1, name.count('/') + 1)})
            for folder in folders:
                archive.writestr(zipfile.ZipInfo(folder), '')
            for name, path in sorted(files.items()):
                archive.write(path, name)

    # Its older builds go.
    for old in builds(out_dir, MOD_ID):
        if old != wotmod:
            old.unlink()
    return wotmod


def compile_script(source: Path, target: Path, name: str) -> None:
    """Compile a script for the client, by Python 2.7, as it is named in the client,
    from its scripts' folder."""
    python = shlex.split(os.environ.get('WGTK_PY27', 'micromamba run -n py27 python'))
    code = 'import py_compile, sys; py_compile.compile(sys.argv[1], cfile=sys.argv[2], dfile=sys.argv[3], doraise=True)'
    target.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run([*python, '-c', code, str(source), str(target), f'scripts/client/gui/mods/{name}'], check=True)


def meta_xml() -> str:
    return (
        '<root>\n'
        f'    <id>{MOD_ID}</id>\n'
        f'    <version>{VERSION}</version>\n'
        f'    <name>{MOD_ID}</name>\n'
        f'    <description>{DESCRIPTION}</description>\n'
        '</root>\n'
    )


def builds(folder: Path, mod_id: str) -> list[Path]:
    """The builds of the mod of this id in a folder, of any version: `<id>_<version>.wotmod`,
    not those of another mod whose id starts with it."""
    pattern = re.compile(re.escape(mod_id) + r'_\d[\w.]*\.wotmod')
    return [path for path in folder.glob('*.wotmod') if pattern.fullmatch(path.name)]


def install(wotmod: Path, game_dir: Path) -> None:
    """Copy the mod built into the game's mods folder, in place of its other versions and
    of the mods it replaces, which the game would load too."""
    target = game_dir / 'mods' / game_version(game_dir)
    target.mkdir(parents=True, exist_ok=True)
    for mod_id in (MOD_ID, *REPLACES):
        for old in builds(target, mod_id):
            if old.name != wotmod.name:
                old.unlink()
                print(f'Removed {old}')
    shutil.copy2(wotmod, target / wotmod.name)
    print(f'Installed {target / wotmod.name}')


def game_version(game_dir: Path) -> str:
    """The game's version, as its `mods` folders are named: `2.4.1.1`."""
    text = (game_dir / 'version.xml').read_text(errors='replace')
    found = re.search(r'<version>\s*v\.([\d.]+)', text)
    if found is None:
        sys.exit(f'Failed to read the game version from {game_dir / "version.xml"}')
    return found.group(1)


if __name__ == '__main__':
    main()
