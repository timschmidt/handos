"""Stands in for the SFTP server: runs the real one, and spoils its answers at random.

Arguments: the real program, and a file with the seed. The seed 0 changes nothing.
"""
import random
import subprocess
import sys

program, seed = sys.argv[1], int(open(sys.argv[2]).read())
rng = random.Random(seed)
p = subprocess.Popen([program], stdout=subprocess.PIPE)
left = rng.randrange(10, 1500)
while data := bytearray(p.stdout.read1(1000)):
    if seed and left < len(data):
        kind = rng.randrange(3)
        if kind == 0:
            data[left] ^= 1 << rng.randrange(8)
        elif kind == 1:
            data[left:left + 4] = rng.choice([b"\0\0\0\0", b"\xff\xff\xff\xff", b"\0\0\1\0", b"\x7f\xff\xff\xff"])
        else:
            del data[left:left + rng.randrange(1, 20)]
        left = rng.randrange(10, 1500)
    else:
        left -= len(data)
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()
