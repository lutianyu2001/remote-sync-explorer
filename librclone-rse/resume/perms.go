package resume

import (
	"context"
	"errors"
	"fmt"
	"io"
	"math/rand/v2"
	"os"
	"slices"
	"sync"

	"github.com/rclone/rclone/fs"
)

// Permissions. On a local disk or an sftp server reached through an ssh command (the
// targets of target.go), rse/copy gives what it writes the permissions of its source,
// read from a source of those same kinds:
//
//   - with keepPermissions, the source's own, as cp -p and rsync -p do;
//   - without it, the source's less the target's umask, as cp and rsync without -p do,
//     and a file that replaces another keeps the permissions of the one it replaces.
//
// Only the nine read, write and execute bits are given. A file gets its permissions as
// its partial file is opened, before anything is written to it, with read and write
// for its owner added until it is complete, which the copy needs to go on; directories
// get theirs once the files in them are done. Where the source or the target is
// another kind, what is written keeps the target's defaults.

// permBits are the bits rse/copy gives.
const permBits os.FileMode = 0o777

// ownerRW are the bits a partial file keeps until it is complete.
const ownerRW os.FileMode = 0o600

// perms is what a job knows of permissions.
type perms struct {
	// source reads the permissions of the source's entries; nil when it cannot.
	source target
	keep   bool

	once  sync.Once
	umask os.FileMode
	err   error
}

// active says whether the job gives permissions at all.
func (j *job) permsActive() bool {
	return j.perms.source != nil && j.target != nil
}

// sourceMode is the permissions of remote on the source, without following a link.
func (j *job) sourceMode(ctx context.Context, remote string) (os.FileMode, error) {
	info, err := j.perms.source.stat(ctx, remote)
	if err != nil {
		return 0, err
	}
	return info.Mode() & permBits, nil
}

// targetUmask is the target's umask, found once by making a file at the root of the
// target's fs, which is there by the time anything is copied into it, and asking what
// it got: the umask takes from the read and write bits asked for, and execute is taken
// away where read is.
func (j *job) targetUmask(ctx context.Context) (os.FileMode, error) {
	j.perms.once.Do(func() {
		name := fmt.Sprintf(".rse-umask.%d%s", rand.Uint64(), PartialSuffix)
		var got os.FileMode
		got, j.perms.err = j.target.probe(ctx, name)
		rw := 0o666 &^ got & 0o666
		j.perms.umask = rw | (rw&0o444)>>2
	})
	return j.perms.umask, j.perms.err
}

// fileMode is the permissions to give remote on the target, a copy of src, where
// replaced says whether the target has a file there; ok is false when the job gives
// none.
func (j *job) fileMode(ctx context.Context, remote string, src fs.Object, replaced bool) (mode os.FileMode, ok bool, err error) {
	if !j.permsActive() {
		return 0, false, nil
	}
	mode, err = j.sourceMode(ctx, src.Remote())
	if err != nil {
		return 0, false, err
	}
	if j.perms.keep {
		return mode, true, nil
	}
	if replaced {
		if info, err := j.target.stat(ctx, remote); err == nil && info.Mode().IsRegular() {
			return info.Mode() & permBits, true, nil
		} else if err != nil && !errors.Is(err, os.ErrNotExist) {
			return 0, false, err
		}
	}
	umask, err := j.targetUmask(ctx)
	if err != nil {
		return 0, false, err
	}
	return mode &^ umask, true, nil
}

// chmodOpen gives the file being written out the permissions mode, with read and write
// for its owner: the bits wanted are given once it is complete.
func chmodOpen(out io.WriteCloser, mode os.FileMode) error {
	f, ok := out.(interface{ Chmod(os.FileMode) error })
	if !ok {
		return nil
	}
	return f.Chmod(mode | ownerRW)
}

// dirMode is a directory of a directory copy on the target, and the source's
// permissions for it.
type dirMode struct {
	remote string
	mode   os.FileMode
}

// dirModes reads, before a directory copy makes anything, the directories that are to
// get permissions, deepest first: all of them when the job keeps the source's, else
// those not there yet. srcDir is the copied directory and dstDir its copy; dirs are
// the directories in it, which target maps to the target's remotes.
func (j *job) dirModes(ctx context.Context, srcDir, dstDir string, dirs []string, target func(string) string) ([]dirMode, error) {
	if !j.permsActive() {
		return nil, nil
	}
	var modes []dirMode
	for i, d := range append([]string{srcDir}, dirs...) {
		mode, err := j.sourceMode(ctx, d)
		if err != nil {
			return nil, err
		}
		remote := dstDir
		if i > 0 {
			remote = target(d)
		}
		if !j.perms.keep {
			info, err := j.target.stat(ctx, remote)
			if err == nil {
				if info.IsDir() {
					continue
				}
			} else if !errors.Is(err, os.ErrNotExist) {
				return nil, err
			}
		}
		modes = append(modes, dirMode{remote: remote, mode: mode})
	}
	slices.SortFunc(modes, func(a, b dirMode) int {
		return depth(b.remote) - depth(a.remote)
	})
	return modes, nil
}

// depth is how many path components remote has.
func depth(remote string) int {
	if remote == "" || remote == "." {
		return 0
	}
	n := 1
	for i := range len(remote) {
		if remote[i] == '/' {
			n++
		}
	}
	return n
}

// giveDirModes gives the directories their permissions, deepest first, less the
// target's umask unless the job keeps the source's. After a copy that did not finish,
// their owner keeps all the bits, so that the next copy can go on in them.
func (j *job) giveDirModes(ctx context.Context, modes []dirMode, unfinished bool) error {
	for _, d := range modes {
		mode := d.mode
		if !j.perms.keep {
			umask, err := j.targetUmask(ctx)
			if err != nil {
				return err
			}
			mode &^= umask
		}
		if unfinished {
			mode |= 0o700
		}
		// A directory the copy did not make, such as an empty one it leaves out.
		if err := j.target.chmod(ctx, d.remote, mode); err != nil && !errors.Is(err, os.ErrNotExist) {
			return err
		}
	}
	return nil
}
