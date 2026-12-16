#!/bin/sh
# Judge `kdlith core path` against the kdlith under test, which the
# fixture lanes build with libkdlith beside it, then against copies of
# it placed where no usable library is.
K="$KDLITH_FX_KDLITH"
case "$(uname -s)" in
Darwin) lib=libkdlith.dylib ;;
*) lib=libkdlith.so ;;
esac
real=$(cd "$(dirname "$K")" && pwd -P)/$lib

"$K" core path > out 2> err
status=$?
test "$status" -eq 0 || { echo "beside: exit $status, expected 0:"; cat err; exit 1; }
test ! -s err || { echo "beside: stderr is not empty:"; cat err; exit 1; }
printf '%s\n' "$real" > want
cmp -s want out || { echo "beside: stdout is not $real:"; cat out; exit 1; }

# Through a link to the binary: the library beside its target.
mkdir -p linked
ln -s "$K" linked/kdlith
linked/kdlith core path > out 2> err
status=$?
test "$status" -eq 0 || { echo "linked: exit $status, expected 0:"; cat err; exit 1; }
cmp -s want out || { echo "linked: stdout is not $real:"; cat out; exit 1; }

# A copy with no library beside it.
mkdir -p alone
cp "$K" alone/kdlith
here=$(pwd -P)
alone/kdlith core path > out 2> err
status=$?
test "$status" -eq 1 || { echo "alone: exit $status, expected 1"; exit 1; }
test ! -s out || { echo "alone: stdout is not empty"; exit 1; }
printf 'error[KDLITH-CLI005]: the core library %s cannot be used: no such file beside the kdlith binary\n  help: Install libkdlith beside kdlith from the same release archive\n' "$here/alone/$lib" > want
cmp -s want err || { echo "alone: stderr differs:"; cat err; exit 1; }

# A copy beside a file that is no library.
echo 'not a library' > "alone/$lib"
alone/kdlith core path > out 2> err
status=$?
test "$status" -eq 1 || { echo "not a library: exit $status, expected 1"; exit 1; }
test ! -s out || { echo "not a library: stdout is not empty"; exit 1; }
grep -q "^error\[KDLITH-CLI005\]: the core library $here/alone/$lib cannot be used: " err || {
    echo "not a library: stderr differs:"
    cat err
    exit 1
}
echo "core path as declared"
