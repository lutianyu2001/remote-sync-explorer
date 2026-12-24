package transfer

import (
	"bytes"
	"context"
	"crypto/rand"
	"fmt"
	"os"
	"path/filepath"
	"testing"

	"github.com/rclone/rclone/fs/accounting"
	"github.com/rclone/rclone/fs/rc"
	"github.com/rclone/rclone/fs/rc/jobs"
	"github.com/stretchr/testify/assert"
	"github.com/stretchr/testify/require"

	_ "github.com/rclone/rclone/backend/local"
	_ "github.com/rclone/rclone/backend/memory"
)

func TestMain(m *testing.M) {
	accounting.Start(context.Background())
	os.Exit(m.Run())
}

var groups int

// call runs an rc method as a job of its own and returns the bytes it transferred.
func call(t *testing.T, method string, in rc.Params) (int64, error) {
	t.Helper()
	groups++
	group := fmt.Sprintf("test/%d", groups)
	in["_group"] = group
	_, _, err := jobs.NewJob(context.Background(), rc.Calls.Get(method).Fn, in)
	return accounting.StatsGroup(context.Background(), group).GetBytes(), err
}

func randomFile(t *testing.T, name string, size int) []byte {
	t.Helper()
	data := make([]byte, size)
	_, _ = rand.Read(data)
	require.NoError(t, os.MkdirAll(filepath.Dir(name), 0o755))
	require.NoError(t, os.WriteFile(name, data, 0o644))
	return data
}

func copyParams(srcFs, srcRemote, dstFs, dstRemote string) rc.Params {
	return rc.Params{"srcFs": srcFs, "srcRemote": srcRemote, "dstFs": dstFs, "dstRemote": dstRemote}
}

func assertFile(t *testing.T, name string, want []byte) {
	t.Helper()
	got, err := os.ReadFile(name)
	require.NoError(t, err)
	assert.True(t, bytes.Equal(got, want), "%s differs", name)
}

// A bucket gets the file; one that is there already is not sent again.
func TestAFileIsCopiedOnce(t *testing.T) {
	src := t.TempDir()
	randomFile(t, filepath.Join(src, "f"), 1000)
	for _, want := range []int64{1000, 0} {
		n, err := call(t, "rse/copy", copyParams(src, "f", ":memory:once", "d/f"))
		require.NoError(t, err)
		assert.Equal(t, want, n)
	}
}

func TestAMovedFileLeavesItsSource(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	for name, size := range map[string]int{"f": 1000, "empty": 0} {
		data := randomFile(t, filepath.Join(src, name), size)
		in := copyParams(src, name, dst, "moved-"+name)
		in["move"] = true
		_, err := call(t, "rse/copy", in)
		require.NoError(t, err)
		assertFile(t, filepath.Join(dst, "moved-"+name), data)
		assert.NoFileExists(t, filepath.Join(src, name))
	}
}

// A directory goes with all but partial files, to a bucket and back; a move leaves only
// the source root, and the directories of what it left out.
func TestDirectories(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	a := randomFile(t, filepath.Join(src, "d", "a"), 1000)
	b := randomFile(t, filepath.Join(src, "d", "sub", "b"), 2000)
	randomFile(t, filepath.Join(src, "d", "sub", "c"+PartialSuffix), 10)
	// rsync's partial directory, and a file of the user's own in one.
	randomFile(t, filepath.Join(src, "d", PartialSuffix, "a"), 10)
	randomFile(t, filepath.Join(src, "d", "sub", PartialSuffix, "x", "y"), 10)
	for i := range 20 {
		require.NoError(t, os.MkdirAll(filepath.Join(src, "d", "deep", fmt.Sprint(i), "empty"), 0o755))
	}

	in := rc.Params{"srcFs": filepath.Join(src, "d"), "dstFs": filepath.Join(dst, "d"), "isDir": true, "createEmptySrcDirs": true}
	n, err := call(t, "rse/copy", in)
	require.NoError(t, err)
	assert.Equal(t, int64(3000), n)
	assertFile(t, filepath.Join(dst, "d", "a"), a)
	assertFile(t, filepath.Join(dst, "d", "sub", "b"), b)
	assert.NoFileExists(t, filepath.Join(dst, "d", "sub", "c"+PartialSuffix))
	assert.NoDirExists(t, filepath.Join(dst, "d", PartialSuffix))
	assert.NoDirExists(t, filepath.Join(dst, "d", "sub", PartialSuffix))
	for i := range 20 {
		assert.DirExists(t, filepath.Join(dst, "d", "deep", fmt.Sprint(i), "empty"))
	}

	in = rc.Params{"srcFs": src, "srcRemote": "d", "dstFs": ":memory:dirs", "dstRemote": "moved", "isDir": true, "move": true}
	n, err = call(t, "rse/copy", in)
	require.NoError(t, err)
	assert.Equal(t, int64(3000), n)
	assert.NoFileExists(t, filepath.Join(src, "d", "a"))
	assert.NoDirExists(t, filepath.Join(src, "d", "deep"))
	assert.FileExists(t, filepath.Join(src, "d", "sub", "c"+PartialSuffix))
	assert.FileExists(t, filepath.Join(src, "d", "sub", PartialSuffix, "x", "y"))

	back := t.TempDir()
	in = rc.Params{"srcFs": ":memory:dirs", "srcRemote": "moved", "dstFs": back, "isDir": true}
	_, err = call(t, "rse/copy", in)
	require.NoError(t, err)
	assertFile(t, filepath.Join(back, "sub", "b"), b)
}

// Partial files are those named as the caller says, and only so.
func TestPartialSuffixIsTheCallers(t *testing.T) {
	src, dst := t.TempDir(), t.TempDir()
	randomFile(t, filepath.Join(src, "a.part"), 10)
	kept := randomFile(t, filepath.Join(src, "b"+PartialSuffix), 20)
	in := rc.Params{"srcFs": src, "dstFs": dst, "isDir": true, "partialSuffix": ".part"}
	_, err := call(t, "rse/copy", in)
	require.NoError(t, err)
	assert.NoFileExists(t, filepath.Join(dst, "a.part"))
	assertFile(t, filepath.Join(dst, "b"+PartialSuffix), kept)
	for _, bad := range []string{"..", "a/b", "a b"} {
		in := rc.Params{"srcFs": src, "dstFs": dst, "isDir": true, "partialSuffix": bad}
		_, err := call(t, "rse/copy", in)
		assert.Error(t, err, bad)
	}
}

func TestChunkable(t *testing.T) {
	for dst, want := range map[string]bool{t.TempDir(): true, ":memory:bucket": false} {
		out, err := rcChunkable(context.Background(), rc.Params{"dstFs": dst})
		require.NoError(t, err)
		assert.Equal(t, rc.Params{"chunkable": want}, out, dst)
	}
	_, err := rcChunkable(context.Background(), rc.Params{"dstFs": "nosuchremote:"})
	assert.Error(t, err)
}
