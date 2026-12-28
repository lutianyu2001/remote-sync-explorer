// Package read registers the rc calls rse/list, rse/open, rse/hash and rse/cancel: the
// files of any remote listed, read from an offset and hashed for the program rclone is
// linked into, which copies them itself.
//
// rse/open answers with the reading end of a pipe, a file descriptor of this process,
// which the caller owns from then on; what the file holds from the offset is written to
// the other end until it ends, the caller closes its end, or rse/cancel names the
// group the call gave. A file that ends early was not read to its end: the caller knows
// its size.
//
// What rse/list found is kept for its group until rse/cancel names it, so that opening
// and hashing a listed file does not ask the remote for it once more, which on a far
// server takes as long as reading a small file does.
package read

import (
	"context"
	"errors"
	"io"
	"os"
	"sync"
	"syscall"
	"time"

	"github.com/rclone/rclone/fs"
	"github.com/rclone/rclone/fs/accounting"
	"github.com/rclone/rclone/fs/hash"
	"github.com/rclone/rclone/fs/operations"
	"github.com/rclone/rclone/fs/rc"
	"github.com/rclone/rclone/fs/walk"
)

func init() {
	rc.Add(rc.Call{
		Path:  "rse/list",
		Fn:    rcList,
		Title: "List a directory and all in it, for rse/open and rse/hash",
		Help: `This takes the following parameters:

- fs - a remote name string e.g. "drive:"
- remote - a path within that remote e.g. "dir"
- group - a name of the caller's choice, for rse/open, rse/hash and rse/cancel

Returns:

- list - an array of objects with Path, Size, ModTime and IsDir, as operations/list
  gives them
`,
	})
	rc.Add(rc.Call{
		Path:  "rse/hash",
		Fn:    rcHash,
		Title: "Hash a file",
		Help: `This takes the following parameters:

- fs - a remote name string e.g. "drive:"
- remote - a path within that remote e.g. "dir/file.txt"
- hashType - the hash, as operations/fsinfo names it
- group - the name given to rse/list, for rse/cancel (default "")

Returns:

- hash - the hash, or "" where the remote has none for the file
`,
	})
	rc.Add(rc.Call{
		Path:  "rse/open",
		Fn:    rcOpen,
		Title: "Open a file for reading through a pipe of this process",
		Help: `This takes the following parameters:

- fs - a remote name string e.g. "drive:"
- remote - a path within that remote e.g. "dir/file.txt"
- offset - where to start reading, in bytes (default 0)
- len - how many bytes to read (default all that follow); a file whose size the remote
  does not tell is read to its end all the same
- group - a name of the caller's choice, for rse/cancel (default "")

Returns:

- fd - the file descriptor to read from, which the caller closes
`,
	})
	rc.Add(rc.Call{
		Path:  "rse/cancel",
		Fn:    rcCancel,
		Title: "End what is under way for a group, and forget what rse/list found for it",
		Help: `This takes the following parameters:

- group - the name given to rse/list, rse/open and rse/hash
`,
	})
}

// reading is one file being written to its pipe, or another call rse/cancel ends.
type reading struct {
	cancel context.CancelFunc
	out    *os.File // nil until the file is open, and where nothing is written
}

var (
	mu     sync.Mutex
	groups = map[string]map[*reading]struct{}{}
	listed = map[string]*listing{}
)

// listing is the files rse/list found in an fs, by their remotes.
type listing struct {
	f     fs.Fs
	files map[string]fs.Object
}

// entry is one entry of a listing, as operations/list gives it.
type entry struct {
	Path    string
	Size    int64
	ModTime string
	IsDir   bool
}

func rcList(ctx context.Context, in rc.Params) (rc.Params, error) {
	f, remote, err := rc.GetFsAndRemote(ctx, in)
	if err != nil {
		return nil, err
	}
	group, err := in.GetString("group")
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithCancel(ctx)
	it := &reading{cancel: cancel}
	it.add(group)
	defer it.end(group)
	list := []entry{}
	found := &listing{f: f, files: map[string]fs.Object{}}
	err = walk.ListR(ctx, f, remote, false, operations.ConfigMaxDepth(ctx, true), walk.ListAll, func(entries fs.DirEntries) error {
		for _, e := range entries {
			o, isFile := e.(fs.Object)
			if isFile {
				found.files[e.Remote()] = o
			}
			list = append(list, entry{Path: e.Remote(), Size: e.Size(), ModTime: e.ModTime(ctx).Format(time.RFC3339Nano), IsDir: !isFile})
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	mu.Lock()
	defer mu.Unlock()
	// Stopped meanwhile, the group has been cancelled, and nothing would forget it.
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	listed[group] = found
	return rc.Params{"list": list}, nil
}

// object is the file remote of f: the one rse/list found for the group, else as the
// remote has it now.
func object(ctx context.Context, f fs.Fs, remote, group string) (fs.Object, error) {
	mu.Lock()
	var o fs.Object
	if l := listed[group]; l != nil && l.f == f {
		o = l.files[remote]
	}
	mu.Unlock()
	if o != nil {
		return o, nil
	}
	return f.NewObject(ctx, remote)
}

func rcHash(ctx context.Context, in rc.Params) (rc.Params, error) {
	f, remote, err := rc.GetFsAndRemote(ctx, in)
	if err != nil {
		return nil, err
	}
	name, err := in.GetString("hashType")
	if err != nil {
		return nil, err
	}
	var ht hash.Type
	if err := ht.Set(name); err != nil {
		return nil, rc.NewErrParamInvalid(err)
	}
	group, err := in.GetString("group")
	if err != nil && !rc.IsErrParamNotFound(err) {
		return nil, err
	}
	ctx, cancel := context.WithCancel(ctx)
	it := &reading{cancel: cancel}
	it.add(group)
	defer it.end(group)
	// A remote that has no hash for the file, or does not find it by the name it lists
	// it by, is no error, as for `operations/stat`.
	none := rc.Params{"hash": ""}
	o, err := object(ctx, f, remote, group)
	if errors.Is(err, fs.ErrorObjectNotFound) {
		return none, nil
	} else if err != nil {
		return nil, err
	}
	sum, err := o.Hash(ctx, ht)
	if err != nil {
		fs.Errorf(o, "Failed to read hash: %v", err)
		return none, ctx.Err()
	}
	return rc.Params{"hash": sum}, nil
}

func rcOpen(ctx context.Context, in rc.Params) (rc.Params, error) {
	f, remote, err := rc.GetFsAndRemote(ctx, in)
	if err != nil {
		return nil, err
	}
	offset, err := in.GetInt64("offset")
	if rc.IsErrParamNotFound(err) {
		offset = 0
	} else if err != nil {
		return nil, err
	}
	length, err := in.GetInt64("len")
	if rc.IsErrParamNotFound(err) {
		length = 0
	} else if err != nil {
		return nil, err
	} else if length <= 0 {
		return nil, rc.NewErrParamInvalid(errors.New("`len` must be positive"))
	}
	group, err := in.GetString("group")
	if err != nil && !rc.IsErrParamNotFound(err) {
		return nil, err
	}
	// Not the call's context, which ends with it.
	readCtx, cancel := context.WithCancel(context.WithoutCancel(ctx))
	it := &reading{cancel: cancel}
	it.add(group)
	fd, err := it.start(readCtx, f, remote, offset, length, group)
	if err != nil {
		it.end(group)
		return nil, err
	}
	return rc.Params{"fd": fd}, nil
}

// start opens the file and writes length bytes of it, all that follow when it is 0 or the
// file's size is not known, to a pipe in the background; it returns the other end of the pipe.
func (it *reading) start(ctx context.Context, f fs.Fs, remote string, offset, length int64, group string) (int64, error) {
	o, err := object(ctx, f, remote, group)
	if err != nil {
		return 0, err
	}
	var options []fs.OpenOption
	if length > 0 {
		options = append(options, &fs.RangeOption{Start: offset, End: offset + length - 1})
	} else if offset > 0 {
		options = append(options, &fs.RangeOption{Start: offset, End: -1})
	}
	src, err := operations.Open(ctx, o, options...)
	if err != nil {
		return 0, err
	}
	r, w, err := os.Pipe()
	if err != nil {
		_ = src.Close()
		return 0, err
	}
	// A descriptor of the caller's own, which no program started meanwhile inherits.
	fd, _, errno := syscall.Syscall(syscall.SYS_FCNTL, r.Fd(), syscall.F_DUPFD_CLOEXEC, 0)
	_ = r.Close()
	if errno != 0 {
		_ = src.Close()
		_ = w.Close()
		return 0, errno
	}
	mu.Lock()
	it.out = w
	mu.Unlock()
	if ctx.Err() != nil {
		_ = w.Close()
	}
	// Accounted as every transfer is, which holds it to the bandwidth limit.
	ctx = accounting.WithStatsGroup(ctx, group)
	tr := accounting.Stats(ctx).NewTransfer(o, nil)
	in := tr.Account(ctx, src)
	go func() {
		defer it.end(group)
		_, err := io.Copy(w, in)
		if err != nil && ctx.Err() == nil {
			fs.Debugf(o, "rse: reading ended: %v", err)
		}
		_ = in.Close()
		_ = w.Close()
		tr.Done(ctx, nil)
	}()
	return int64(fd), nil
}

// add keeps the reading for rse/cancel.
func (it *reading) add(group string) {
	mu.Lock()
	defer mu.Unlock()
	if groups[group] == nil {
		groups[group] = map[*reading]struct{}{}
	}
	groups[group][it] = struct{}{}
}

// end forgets the reading.
func (it *reading) end(group string) {
	it.cancel()
	mu.Lock()
	defer mu.Unlock()
	delete(groups[group], it)
	if len(groups[group]) == 0 {
		delete(groups, group)
	}
}

func rcCancel(_ context.Context, in rc.Params) (rc.Params, error) {
	group, err := in.GetString("group")
	if err != nil {
		return nil, err
	}
	mu.Lock()
	delete(listed, group)
	for it := range groups[group] {
		it.cancel()
		if it.out != nil {
			// The next write fails, and a reader waiting on the pipe sees its end.
			_ = it.out.Close()
		}
	}
	mu.Unlock()
	return nil, nil
}
