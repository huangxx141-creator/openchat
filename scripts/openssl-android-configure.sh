#!/bin/sh
# NDK r26d identifies as LLVM 17 but cannot assemble OpenSSL 3.6's x86
# SM3/SM4 instructions. These algorithms are not used by our SQLCipher suite.
# Keep assembly acceleration enabled for AES, SHA and the ARM targets.
for arg do
    if [ "$arg" = linux-x86_64 ]; then
        exec perl "$@" no-sm3 no-sm4
    fi
done
exec perl "$@"
