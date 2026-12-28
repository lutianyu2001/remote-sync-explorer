#!/bin/sh
# Installs the program from the release archive this script came in, or uninstalls it, as the
# installers of Rust's release archives do, with the GNU directory names: POSIX sh, so that it
# runs under dash, bash, BusyBox and macOS's `/bin/sh`.
#
#   ./install.sh                        into /usr/local (needs sudo)
#   ./install.sh --prefix=$HOME/.local  into a directory of your own
#   ./install.sh --uninstall            takes out what it installed
#
# Each installed file (`file:PATH`) and directory (`dir:PATH`) is listed in `LIBDIR/NAME/manifest`,
# as in Rust's installer, and the script copies itself there
# as `uninstall.sh`, which takes out every file the manifest lists without the archive. The
# archive's `uninstall.sh` is this script too: run under that name, it uninstalls.
#
# Copied into a project as `scripts/install.sh`, changed only where marked Per project; the
# release workflow packs it at the top of each archive as `install.sh` and as `uninstall.sh`.
set -eu

# Per project: the program's name (the file at the archive's top, installed as `BINDIR/NAME`),
# the man pages as their paths in the archive under `man/` (installed under `MANDIR` by the rest
# of the path), and what else the archive holds for the user (installed in `DOCDIR`); a name the
# archive lacks is skipped.
NAME=rse
MAN_PAGES='man/man1/rse.1 man/zh_CN/man1/rse.1'
DOCS='README.md LICENSE VERSIONS third-party'

usage() {
    cat <<EOF
Usage: ./install.sh [OPTION]...
       ./uninstall.sh [--prefix=DIR] [--destdir=DIR] [--libdir=DIR]

Installs $NAME, or with --uninstall takes it out again.

  --prefix=DIR    install under DIR (default: /usr/local)
  --destdir=DIR   stage the installation under DIR, for packaging
  --bindir=DIR    the program (default: PREFIX/bin)
  --libdir=DIR    the manifest and uninstall.sh, in LIBDIR/$NAME (default: PREFIX/lib)
  --mandir=DIR    the manual (default: PREFIX/share/man)
  --docdir=DIR    README and licenses (default: PREFIX/share/doc/$NAME)
  --uninstall     take out what an earlier install put under PREFIX
  --verbose       name each file installed or removed
  --help          show this help

Installed, PREFIX/lib/$NAME/uninstall.sh takes it out again; it takes no options.
EOF
}

say() { printf '%s: %s\n' "$self" "$1"; }
die() {
    printf '%s: %s\n' "$self" "$1" >&2
    exit 1
}
verbose() { if [ "$verbose" = 1 ]; then say "$1"; fi; }

self=$(basename "$0")
here=$(cd "$(dirname "$0")" && pwd)

prefix=/usr/local destdir='' bindir='' libdir='' mandir='' docdir='' verbose=0 mode=install
case $self in uninstall.sh) mode=uninstall ;; esac
# The copy an install leaves knows its own place: `LIBDIR/NAME/uninstall.sh`.
installed=0
if [ "$mode" = uninstall ] && [ -f "$here/manifest" ]; then installed=1; fi

for arg in "$@"; do
    if [ "$installed" = 1 ]; then die "\`$self\` does not take any arguments"; fi
    case $arg in
        --prefix=*) prefix=${arg#*=} ;;
        --destdir=*) destdir=${arg#*=} ;;
        --bindir=*) bindir=${arg#*=} ;;
        --libdir=*) libdir=${arg#*=} ;;
        --mandir=*) mandir=${arg#*=} ;;
        --docdir=*) docdir=${arg#*=} ;;
        --uninstall) mode=uninstall ;;
        --verbose) verbose=1 ;;
        --help | -h) usage; exit 0 ;;
        *) die "option \`$arg\` is not recognized; see \`--help\`" ;;
    esac
done

if [ "$installed" = 1 ]; then
    lib=$here
else
    [ -n "$prefix" ] || die 'the prefix is empty'
    case $prefix in /*) ;; *) prefix=$(pwd)/$prefix ;; esac
    : "${bindir:=$prefix/bin}" "${libdir:=$prefix/lib}" "${mandir:=$prefix/share/man}"
    : "${docdir:=$prefix/share/doc/$NAME}"
    lib=$destdir$libdir/$NAME
fi

# Takes out each file and directory the manifest lists, then the directories they were in
# that are left empty, the deepest first.
uninstall() {
    [ -f "$lib/manifest" ] || die "$NAME is not installed there: no \`$lib/manifest\`"
    while IFS= read -r entry; do
        case $entry in
            file:*) rm -f "${entry#file:}" ;;
            dir:*) rm -rf "${entry#dir:}" ;;
            *) continue ;;
        esac
        verbose "removed ${entry#*:}"
    done <"$lib/manifest"
    while IFS= read -r entry; do
        case $entry in file:* | dir:*) dirname "${entry#*:}" ;; esac
    done <"$lib/manifest" | sort -ru | while IFS= read -r dir; do
        rmdir "$dir" 2>/dev/null || true
    done
    rm -f "$lib/manifest" "$lib/uninstall.sh"
    rmdir "$lib" 2>/dev/null || true
}

if [ "$mode" = uninstall ]; then
    uninstall
    say "$NAME is uninstalled."
    exit 0
fi

[ -f "$here/$NAME" ] || die "\`$here/$NAME\` is missing: run the \`install.sh\` that came in the archive"
[ "$destdir$prefix" != "$here" ] || die 'cannot install into the directory of the archive'

# Whether the first directory that exists on the way to `$1` is writable.
writable() {
    d=$1
    while [ ! -d "$d" ]; do d=$(dirname "$d"); done
    [ -w "$d" ]
}
for dir in "$destdir$bindir" "$destdir$libdir" "$destdir$mandir" "$destdir$docdir"; do
    writable "$dir" ||
        die "can't write to \`$dir\`: run it with \`sudo\`, or install elsewhere with \`--prefix=\$HOME/.local\`"
done

# An earlier install's files go first, so that none it had and this one has not stays.
if [ -f "$lib/manifest" ]; then uninstall; fi
mkdir -p "$lib"
: >"$lib/manifest"

# Puts the file `$1` at `$2` with mode `$3`, through a name beside it, so that a running program
# keeps its old file and nothing is left half written; then lists `$2` in the manifest.
put() {
    mkdir -p "$(dirname "$2")"
    cp "$1" "$2.tmp.$$"
    chmod "$3" "$2.tmp.$$"
    mv -f "$2.tmp.$$" "$2"
    printf 'file:%s\n' "$2" >>"$lib/manifest"
    verbose "installed $2"
}

# Puts the directory `$1` at `$2`, its files readable by all, and lists `$2` in the manifest.
put_dir() {
    mkdir -p "$(dirname "$2")"
    rm -rf "$2.tmp.$$"
    cp -R "$1" "$2.tmp.$$"
    find "$2.tmp.$$" -type d -exec chmod 755 {} + -o -type f -exec chmod 644 {} +
    rm -rf "$2"
    mv "$2.tmp.$$" "$2"
    printf 'dir:%s\n' "$2" >>"$lib/manifest"
    verbose "installed $2"
}

put "$here/$NAME" "$destdir$bindir/$NAME" 755
for page in $MAN_PAGES; do
    if [ -f "$here/$page" ]; then put "$here/$page" "$destdir$mandir/${page#man/}" 644; fi
done
for doc in $DOCS; do
    if [ -f "$here/$doc" ]; then
        put "$here/$doc" "$destdir$docdir/$doc" 644
    elif [ -d "$here/$doc" ]; then
        put_dir "$here/$doc" "$destdir$docdir/$doc"
    fi
done
cp "$0" "$lib/uninstall.sh.tmp.$$"
chmod 755 "$lib/uninstall.sh.tmp.$$"
mv -f "$lib/uninstall.sh.tmp.$$" "$lib/uninstall.sh"

say "$NAME is installed in \`$bindir\`."
say "to uninstall: \`$libdir/$NAME/uninstall.sh\`"
case ":${PATH:-}:" in
    *":$bindir:"*) ;;
    *) say "\`$bindir\` is not on your \`PATH\`; add it in your shell's profile" ;;
esac
