package resume

import (
	"os"
	"path/filepath"
	"syscall"
	"testing"

	"github.com/rclone/rclone/fs/rc"
	"github.com/stretchr/testify/assert"
	"github.com/stretchr/testify/require"
)

// umask is this process's umask, which the local disk and the fake sftp server apply.
func umask(t *testing.T) os.FileMode {
	t.Helper()
	m := syscall.Umask(0)
	syscall.Umask(m)
	return os.FileMode(m)
}

func assertMode(t *testing.T, name string, want os.FileMode) {
	t.Helper()
	info, err := os.Lstat(name)
	require.NoError(t, err)
	assert.Equal(t, want, info.Mode()&os.ModePerm, "%s", name)
}

// writeWithMode makes the file name with mode and returns its contents.
func writeWithMode(t *testing.T, name string, size int, mode os.FileMode) []byte {
	t.Helper()
	data := randomFile(t, name, size)
	require.NoError(t, os.Chmod(name, mode))
	return data
}

func keep(p rc.Params) rc.Params {
	p["keepPermissions"] = true
	return p
}

// Without keepPermissions a copy has its source's permissions less the umask, as cp
// gives them; with it, the source's own. A private file stays private either way.
func TestFilePermissions(t *testing.T) {
	u := umask(t)
	src, dst := t.TempDir(), t.TempDir()
	for name, mode := range map[string]os.FileMode{"private": 0o600, "shared": 0o664, "tool": 0o755, "empty": 0o640} {
		size := mib
		if name == "empty" {
			size = 0
		}
		writeWithMode(t, filepath.Join(src, name), size, mode)
	}
	for _, kept := range []bool{false, true} {
		out := filepath.Join(dst, map[bool]string{false: "plain", true: "kept"}[kept])
		require.NoError(t, os.Mkdir(out, 0o755))
		for _, name := range []string{"private", "shared", "tool", "empty"} {
			p := copyParams(src, name, out, "")
			if kept {
				p = keep(p)
			}
			_, err := call(t, "rse/copy", p)
			require.NoError(t, err)
		}
		want := func(m os.FileMode) os.FileMode {
			if kept {
				return m
			}
			return m &^ u
		}
		assertMode(t, filepath.Join(out, "private"), 0o600)
		assertMode(t, filepath.Join(out, "shared"), want(0o664))
		assertMode(t, filepath.Join(out, "tool"), want(0o755))
		assertMode(t, filepath.Join(out, "empty"), want(0o640))
	}
}

// A file that replaces another keeps the permissions of the one it replaces, unless
// the copy keeps the source's.
func TestReplacedFilePermissions(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	writeWithMode(t, filepath.Join(src, "f"), mib, 0o640)
	writeWithMode(t, filepath.Join(dst, "f"), 10, 0o600)
	_, err := call(t, "rse/copy", copyParams(src, "f", dst, ""))
	require.NoError(t, err)
	assertMode(t, filepath.Join(dst, "f"), 0o600)

	require.NoError(t, os.WriteFile(filepath.Join(src, "f"), []byte("changed"), 0o640))
	_, err = call(t, "rse/copy", keep(copyParams(src, "f", dst, "")))
	require.NoError(t, err)
	assertMode(t, filepath.Join(dst, "f"), 0o640)
}

// A file that its owner cannot write is still copied, and gets that at the end.
func TestReadOnlyFile(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	data := writeWithMode(t, filepath.Join(src, "f"), mib, 0o444)
	_, err := call(t, "rse/copy", keep(copyParams(src, "f", dst, "")))
	require.NoError(t, err)
	assertFile(t, filepath.Join(dst, "f"), data)
	assertMode(t, filepath.Join(dst, "f"), 0o444)
}

// A directory copy gives its directories theirs too: those it makes, or all of them
// when it keeps the source's.
func TestDirectoryPermissions(t *testing.T) {
	u := umask(t)
	src, dst := t.TempDir(), t.TempDir()
	tree := filepath.Join(src, "tree")
	writeWithMode(t, filepath.Join(tree, "secret", "key"), 100, 0o600)
	writeWithMode(t, filepath.Join(tree, "pub", "x"), 100, 0o644)
	require.NoError(t, os.Mkdir(filepath.Join(tree, "empty"), 0o750))
	require.NoError(t, os.Chmod(filepath.Join(tree, "secret"), 0o700))
	require.NoError(t, os.Chmod(filepath.Join(tree, "pub"), 0o755))
	require.NoError(t, os.Chmod(tree, 0o751))

	p := copyParams(filepath.Join(src, "tree"), "", filepath.Join(dst, "tree"), "")
	p["isDir"], p["createEmptySrcDirs"] = true, true
	_, err := call(t, "rse/copy", p)
	require.NoError(t, err)
	out := filepath.Join(dst, "tree")
	assertMode(t, out, 0o751&^u)
	assertMode(t, filepath.Join(out, "secret"), 0o700)
	assertMode(t, filepath.Join(out, "secret", "key"), 0o600)
	assertMode(t, filepath.Join(out, "pub"), 0o755&^u)
	assertMode(t, filepath.Join(out, "empty"), 0o750&^u)

	// Copied again into what is there: the directories keep theirs, unless kept.
	require.NoError(t, os.Chmod(filepath.Join(out, "pub"), 0o700))
	_, err = call(t, "rse/copy", p)
	require.NoError(t, err)
	assertMode(t, filepath.Join(out, "pub"), 0o700)
	_, err = call(t, "rse/copy", keep(p))
	require.NoError(t, err)
	assertMode(t, filepath.Join(out, "pub"), 0o755)
	assertMode(t, out, 0o751)
}

// An upload to an sftp server and a download from one give permissions as a copy on
// the local disk does.
func TestSftpPermissions(t *testing.T) {
	home := t.TempDir()
	local := t.TempDir()
	writeWithMode(t, filepath.Join(local, "key"), mib, 0o600)
	writeWithMode(t, filepath.Join(local, "group"), mib, 0o640)
	require.NoError(t, os.Mkdir(filepath.Join(home, "up"), 0o755))
	// Absolute, as rclone keeps an fs by its name, which does not hold the home.
	remote := sftpRemote(t, home, filepath.Join(home, "up"))
	_, err := call(t, "rse/copy", copyParams(local, "key", remote, ""))
	require.NoError(t, err)
	_, err = call(t, "rse/copy", keep(copyParams(local, "group", remote, "")))
	require.NoError(t, err)
	assertMode(t, filepath.Join(home, "up", "key"), 0o600)
	assertMode(t, filepath.Join(home, "up", "group"), 0o640)

	down := t.TempDir()
	_, err = call(t, "rse/copy", keep(copyParams(remote, "group", down, "")))
	require.NoError(t, err)
	assertMode(t, filepath.Join(down, "group"), 0o640)
	_, err = call(t, "rse/copy", copyParams(remote, "key", down, ""))
	require.NoError(t, err)
	assertMode(t, filepath.Join(down, "key"), 0o600)
}
