// The Accounts key row's pasteboard calls, one per function, each inside its own @try. An
// Objective-C exception is caught here and never unwinds into Rust: the release profile's
// panic = "abort" ends the process at the first Rust frame an unwind reaches, so objc2's catch,
// whose closure is a Rust frame, can't contain it. This is the tree's one native shim.
//
// Memory: built with -fobjc-arc and -fobjc-arc-exceptions, so ARC also releases what a call held
// when it threw. A pointer Rust passes in is borrowed for the call and never kept. An object
// handed to Rust leaves at +1 through CFBridgingRetain, and only kumochi_kp_release gives that +1
// back. Every out-parameter is set before the guarded call, so a throw leaves it empty. Each call
// drains its own autorelease pool, because the caller is a worker thread.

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
        } @catch (id thrown) {
            return KP_THREW;
        }
    }
}

// Gives back the +1 an object left this file with. CFRelease raises no Objective-C exception.
void kumochi_kp_release(void *object) {
    CFRelease(object);
}

int kumochi_kp_change_count(void *board, intptr_t *count) {
    *count = 0;
    @autoreleasepool {
        @try {
            *count = [(__bridge NSPasteboard *)board changeCount];
            return KP_OK;
        } @catch (id thrown) {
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
            *count = items.count;
            if (items.count == 1) {
                *item = (void *)CFBridgingRetain(items.firstObject);
            }
            return KP_OK;
        } @catch (id thrown) {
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
            *len = data.length;
            if (data.length <= cap) {
                [data getBytes:buf length:data.length];
            }
            return KP_OK;
        } @catch (id thrown) {
            return KP_THREW;
        }
    }
}

// Test support, never called by the product.

// A plain NSObject at +1: any pasteboard selector sent to it raises.
int kumochi_kp_test_object(void **object) {
    *object = (void *)CFBridgingRetain([NSObject new]);
    return KP_OK;
}

// A private pasteboard at +1, which never touches the user's clipboard.
int kumochi_kp_test_board(void **board) {
    *board = NULL;
    @autoreleasepool {
        @try {
            *board = (void *)CFBridgingRetain([NSPasteboard pasteboardWithUniqueName]);
            return KP_OK;
        } @catch (id thrown) {
            return KP_THREW;
        }
    }
}

// Replaces the private board's contents with items copies of the UTF-8 bytes, or with one item
// holding them only as plain data of another type when items is 0.
int kumochi_kp_test_put(void *board, const uint8_t *bytes, size_t len, size_t items) {
    @autoreleasepool {
        @try {
            NSPasteboard *target = (__bridge NSPasteboard *)board;
            NSData *data = [NSData dataWithBytes:bytes length:len];
            NSMutableArray<NSPasteboardItem *> *written = [NSMutableArray array];
            for (size_t index = 0; index < (items == 0 ? 1 : items); index++) {
                NSPasteboardItem *item = [NSPasteboardItem new];
                NSPasteboardType type = items == 0 ? @"ai.kumochi.test.other" : NSPasteboardTypeString;
                [item setData:data forType:type];
                [written addObject:item];
            }
            [target clearContents];
            return [target writeObjects:written] ? KP_OK : KP_NIL;
        } @catch (id thrown) {
            return KP_THREW;
        }
    }
}

// Ends the private board for every process.
int kumochi_kp_test_forget(void *board) {
    @autoreleasepool {
        @try {
            [(__bridge NSPasteboard *)board releaseGlobally];
            return KP_OK;
        } @catch (id thrown) {
            return KP_THREW;
        }
    }
}
