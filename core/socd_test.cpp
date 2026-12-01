// Checks FBNeo's "Simultaneous Neutral" (fbneo-socd = 1) against the SFIV/SFV mods' rule: a pair
// held together (left + right, up + down) is neutral, and nothing depends on earlier frames.
// Build against a joyprocess.h folder: c++ -std=c++11 -I <folder> socd_test.cpp
#include <cstdio>
#include <cstring>

typedef unsigned char UINT8;
typedef signed char INT8;
typedef unsigned short UINT16;
typedef short INT16;
typedef int INT32;
typedef unsigned int UINT32;
#define SCAN_VAR(x)
static INT32 bBurnRunAheadFrame = 0;

#include "joyprocess.h"

// The CPS-3 driver's layout (cps3run.cpp): both players in one word, player 2 in the high byte.
static const UINT16 UP = 0x0001, DOWN = 0x0002, LEFT = 0x0004, RIGHT = 0x0008;

static UINT16 directions(unsigned bits) {
	return (UINT16)((bits & 0x0f) | ((bits & 0xf0) << 4));
}

static UINT16 rule(UINT16 inp) {
	for (int shift = 0; shift <= 8; shift += 8) {
		const UINT16 ud = (UINT16)((UP | DOWN) << shift), lr = (UINT16)((LEFT | RIGHT) << shift);
		if ((inp & ud) == ud) inp &= (UINT16)~ud;
		if ((inp & lr) == lr) inp &= (UINT16)~lr;
	}
	return inp;
}

static UINT16 frame(ClearOpposite<2, UINT16>& clear, UINT16 inp) {
	clear.check(0, inp, UP, DOWN, LEFT, RIGHT, 1);
	clear.check(1, inp, UP << 8, DOWN << 8, LEFT << 8, RIGHT << 8, 1);
	return inp;
}

int main() {
	const UINT16 buttons = 0x70f0;
	int failures = 0;
	for (unsigned before = 0; before < 256; before++) {
		for (unsigned now = 0; now < 256; now++) {
			ClearOpposite<2, UINT16> clear;
			clear.reset();
			frame(clear, directions(before));
			const UINT16 inp = (UINT16)(directions(now) | buttons);
			const UINT16 got = frame(clear, inp);
			const UINT16 want = rule(inp);
			if (got != want) {
				if (failures < 5)
					printf("last frame %04x, this frame %04x: got %04x, want %04x\n", directions(before), inp, got, want);
				failures++;
			}
		}
	}
	if (failures) {
		printf("FAIL: %d of 65536 cases differ from the mods' rule\n", failures);
		return 1;
	}
	printf("PASS: all 65536 cases match the mods' rule\n");
	return 0;
}
