package read

import (
	"bytes"
	"context"
	"crypto/md5"
	"encoding/hex"
	"io"
	"os"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/rclone/rclone/fs"
	"github.com/rclone/rclone/fs/accounting"
	"github.com/rclone/rclone/fs/operations"
	"github.com/rclone/rclone/fs/rc"
	"github.com/stretchr/testify/assert"
	"github.com/stretchr/testify/require"

	_ "github.com/rclone/rclone/backend/memory"
)

func TestMain(m *testing.M) {
	accounting.Start(context.Background())
	os.Exit(m.Run())
}

// put writes data at name in the memory remote remote.
func put(t *testing.T, remote, name string, data []byte) fs.Object {
	t.Helper()
	ctx := context.Background()
	f, err := fs.NewFs(ctx, remote)
	require.NoError(t, err)
	o, err := operations.Rcat(ctx, f, name, io.NopCloser(bytes.NewReader(data)), time.Now(), nil)
	require.NoError(t, err)
	return o
}

// open calls rse/open and returns the pipe's reading end.
func open(t *testing.T, in rc.Params) *os.File {
	t.Helper()
	out, err := rcOpen(context.Background(), in)
	require.NoError(t, err)
	fd, err := out.GetInt64("fd")
	require.NoError(t, err)
	return os.NewFile(uintptr(fd), "pipe")
}

func TestAFileIsReadFromAnOffset(t *testing.T) {
	data := bytes.Repeat([]byte("0123456789abcdef"), 64*1024)
	put(t, ":memory:open", "d/f", data)
	for _, offset := range []int{0, 10, len(data) - 1} {
		r := open(t, rc.Params{"fs": ":memory:open", "remote": "d/f", "offset": offset})
		got, err := io.ReadAll(r)
		require.NoError(t, err)
		assert.True(t, bytes.Equal(data[offset:], got), offset)
		require.NoError(t, r.Close())
	}
	for _, part := range [][2]int{{0, 1}, {10, 4096}, {len(data) - 5, 5}, {len(data) - 5, 100}} {
		r := open(t, rc.Params{"fs": ":memory:open", "remote": "d/f", "offset": part[0], "len": part[1]})
		got, err := io.ReadAll(r)
		require.NoError(t, err)
		assert.True(t, bytes.Equal(data[part[0]:min(part[0]+part[1], len(data))], got), part)
		require.NoError(t, r.Close())
	}
	_, err := rcOpen(context.Background(), rc.Params{"fs": ":memory:open", "remote": "none"})
	assert.ErrorIs(t, err, fs.ErrorObjectNotFound)
	_, err = rcOpen(context.Background(), rc.Params{"fs": ":memory:open", "remote": "d/f", "len": 0})
	assert.True(t, rc.IsErrParamInvalid(err))
}

// A cancelled read ends, though nobody takes what the pipe holds, and leaves nothing
// behind.
func TestACancelledReadEnds(t *testing.T) {
	data := make([]byte, 1<<20)
	put(t, ":memory:cancel", "f", data)
	r := open(t, rc.Params{"fs": ":memory:cancel", "remote": "f", "group": "stopped"})
	defer func() { _ = r.Close() }()
	_, err := rcCancel(context.Background(), rc.Params{"group": "stopped"})
	require.NoError(t, err)
	got, err := io.ReadAll(r)
	require.NoError(t, err)
	assert.Less(t, len(got), len(data))
	assert.Eventually(t, func() bool {
		mu.Lock()
		defer mu.Unlock()
		return len(groups["stopped"]) == 0
	}, 10*time.Second, 10*time.Millisecond)
}

// What a listing found is opened and hashed without asking the remote for it again,
// until its group is cancelled.
func TestAListedFileIsKeptForItsGroup(t *testing.T) {
	ctx := context.Background()
	data := []byte("kept")
	o := put(t, ":memory:list", "d/sub/f", data)
	out, err := rcList(ctx, rc.Params{"fs": ":memory:list", "remote": "d", "group": "g"})
	require.NoError(t, err)
	list := out["list"].([]entry)
	require.Len(t, list, 2)
	slices.SortFunc(list, func(a, b entry) int { return strings.Compare(a.Path, b.Path) })
	assert.Equal(t, entry{Path: "d/sub", Size: list[0].Size, ModTime: list[0].ModTime, IsDir: true}, list[0])
	assert.Equal(t, entry{Path: "d/sub/f", Size: 4, ModTime: o.ModTime(ctx).Format(time.RFC3339Nano)}, list[1])

	require.NoError(t, o.Remove(ctx))
	hashed := func(group string) string {
		out, err := rcHash(ctx, rc.Params{
			"fs": ":memory:list", "remote": "d/sub/f", "hashType": "md5", "group": group,
		})
		require.NoError(t, err)
		return out["hash"].(string)
	}
	want := md5.Sum(data)
	assert.Equal(t, hex.EncodeToString(want[:]), hashed("g"))
	in := rc.Params{"fs": ":memory:list", "remote": "d/sub/f", "group": "g"}
	r := open(t, in)
	got, err := io.ReadAll(r)
	require.NoError(t, err)
	assert.Equal(t, data, got)
	require.NoError(t, r.Close())

	assert.Equal(t, "", hashed("another"), "gone")
	_, err = rcCancel(ctx, rc.Params{"group": "g"})
	require.NoError(t, err)
	assert.Equal(t, "", hashed("g"), "forgotten")
}
