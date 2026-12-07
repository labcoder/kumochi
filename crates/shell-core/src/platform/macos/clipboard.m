// The Accounts key row's pasteboard calls, one per function, each pasteboard call inside its own
// @try. An Objective-C exception the guarded call raises is caught here and never unwinds into
// Rust: the release profile's panic = "abort" ends the process at the first Rust frame an unwind
// reaches, so objc2's catch, whose closure is a Rust frame, can't contain it. This is the tree's
// one native shim. Pool drains and kumochi_kp_release are unguarded: only a -dealloc could raise
// there, and Kumochi registers no pasteboard data provider; such a raise would abort, not unwind.
//
// Memory: built with -fobjc-arc and -fobjc-arc-exceptions, so ARC also releases what a call held
// when it threw. A pointer Rust passes in is borrowed for the call and never kept. An object
// handed to Rust leaves at +1 through CFBridgingRetain, and only kumochi_kp_release gives that +1
// back. Every out-parameter is cleared before the guarded call. After a non-OK status the caller
// ignores count and len, but still takes and releases whatever board or item the shim left. Each
// call drains its own autorelease pool, because the caller is a worker thread.

#import <AppKit/AppKit.h>
#include <stddef.h>
#include <stdint.h>

enum { KP_OK = 0, KP_NIL = 1, KP_THREW = 2 };

// The general pasteboard, at +1.
int kumochi_kp_general(void **board) {
    *board = NULL;
    @autoreleasepool {
        @try {
            NSPasteboard *general = [NSPasteboard generalPasteboard];
            if (general == nil) {
                return KP_NIL;
            }
            *board = (void *)CFBridgingRetain(general);
            return KP_OK;
        } @catch (...) {
            return KP_THREW;
        }
    }
}

// Gives back the +1 an object left this file with. The pool frees whatever a final release
// autoreleases on the worker thread.
void kumochi_kp_release(void *object) {
    @autoreleasepool {
        CFRelease(object);
    }
}

int kumochi_kp_change_count(void *board, intptr_t *count) {
    *count = 0;
    @autoreleasepool {
        @try {
            *count = [(__bridge NSPasteboard *)board changeCount];
            return KP_OK;
        } @catch (...) {
            return KP_THREW;
        }
    }
}

// The board's item count and, when it holds exactly one item, that item at +1.
int kumochi_kp_items(void *board, size_t *count, void **item) {
    *count = 0;
    *item = NULL;
    @autoreleasepool {
        @try {
            NSArray<NSPasteboardItem *> *items = [(__bridge NSPasteboard *)board pasteboardItems];
            if (items == nil) {
                return KP_NIL;
            }
            NSUInteger n = items.count;
            *count = n;
            if (n == 1) {
                *item = (void *)CFBridgingRetain(items.firstObject);
            }
            return KP_OK;
        } @catch (...) {
            return KP_THREW;
        }
    }
}

// The item's UTF-8 text length, its bytes copied into buf only when they fit in cap. Only
// NSPasteboardTypeString (public.utf8-plain-text) is asked for.
int kumochi_kp_utf8(void *item, uint8_t *buf, size_t cap, size_t *len) {
    *len = 0;
    @autoreleasepool {
        @try {
            NSData *data = [(__bridge NSPasteboardItem *)item dataForType:NSPasteboardTypeString];
            if (data == nil) {
                return KP_NIL;
            }
            NSUInteger length = data.length;
            *len = length;
            if (length <= cap) {
                [data getBytes:buf length:length];
            }
            return KP_OK;
        } @catch (...) {
            return KP_THREW;
        }
    }
}
