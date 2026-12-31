// Drags over a window of the app under test, without a mouse: each step goes
// to the page's own view, as AppKit sends it, with a pasteboard of its own
// (not the shared drag pasteboard) filled the way the Dock fills one for a
// file dragged out of a stack. Loaded by e2e/fixtures/native-drag.ts.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#include <string>

typedef struct napi_env__ *napi_env;
typedef struct napi_value__ *napi_value;
typedef struct napi_callback_info__ *napi_callback_info;
extern "C" {
int napi_create_function(napi_env, const char *, size_t, napi_value (*)(napi_env, napi_callback_info), void *, napi_value *);
int napi_get_cb_info(napi_env, napi_callback_info, size_t *, napi_value *, napi_value *, void **);
int napi_get_buffer_info(napi_env, napi_value, void **, size_t *);
int napi_get_value_string_utf8(napi_env, napi_value, char *, size_t, size_t *);
int napi_create_int64(napi_env, int64_t, napi_value *);
}

@interface TestDrag : NSObject <NSDraggingInfo>
@property(strong) NSPasteboard *draggingPasteboard;
@property(weak) NSWindow *draggingDestinationWindow;
@property NSPoint draggingLocation;
@end
@implementation TestDrag
@synthesize draggingFormation, animatesToDestination, numberOfValidItemsForDrop;
- (NSDragOperation)draggingSourceOperationMask { return NSDragOperationCopy | NSDragOperationLink | NSDragOperationGeneric; }
- (NSPoint)draggedImageLocation { return self.draggingLocation; }
- (NSImage *)draggedImage { return nil; }
- (id)draggingSource { return nil; }
- (NSInteger)draggingSequenceNumber { return 1; }
- (void)slideDraggedImageTo:(NSPoint)point {}
- (NSArray *)namesOfPromisedFilesDroppedAtDestination:(NSURL *)folder { return nil; }
- (NSSpringLoadingHighlight)springLoadingHighlight { return NSSpringLoadingHighlightNone; }
- (void)resetSpringLoading {}
- (void)enumerateDraggingItemsWithOptions:(NSDraggingItemEnumerationOptions)options
                                  forView:(NSView *)view
                                  classes:(NSArray<Class> *)classes
                            searchOptions:(NSDictionary *)search
                               usingBlock:(void (^)(NSDraggingItem *, NSInteger, BOOL *))block {}
@end

static PasteboardRef pasteboard;

static void put(NSUInteger item, NSString *flavor, NSData *data, PasteboardFlavorFlags flags) {
  PasteboardPutItemFlavor(pasteboard, (PasteboardItemID)item, (__bridge CFStringRef)flavor, (__bridge CFDataRef)data, flags);
}
/** Each item is `{ file }`, `{ reference }` (the same as a file reference) or `{ text, url }`. */
static void fill(NSArray<NSDictionary<NSString *, NSString *> *> *items) {
  if (!pasteboard) PasteboardCreate(kPasteboardUniqueName, &pasteboard);
  PasteboardClear(pasteboard);
  [items enumerateObjectsUsingBlock:^(NSDictionary<NSString *, NSString *> *item, NSUInteger index, BOOL *) {
    NSURL *file = item[@"file"] ? [NSURL fileURLWithPath:item[@"file"]] : nil;
    if (item[@"reference"]) file = [NSURL fileURLWithPath:item[@"reference"]].fileReferenceURL;
    if (file) {
      put(index + 1, @"public.file-url", [file.absoluteString dataUsingEncoding:NSUTF8StringEncoding], 0);
      put(index + 1, @"local-file-url", NSData.data, kPasteboardFlavorSenderOnly);
    }
    if (item[@"url"]) put(index + 1, @"public.url", [item[@"url"] dataUsingEncoding:NSUTF8StringEncoding], 0);
    if (item[@"text"]) put(index + 1, @"public.utf8-plain-text", [item[@"text"] dataUsingEncoding:NSUTF8StringEncoding], 0);
  }];
}

static NSView *pageView(NSView *view) {
  if ([NSStringFromClass(view.class) isEqualToString:@"WebContentsViewCocoa"]) return view;
  for (NSView *child in view.subviews)
    if (NSView *found = pageView(child)) return found;
  return nil;
}

/** `(window handle, JSON of { step, x, y, items? })`; -1 without a page. */
static napi_value step(napi_env env, napi_callback_info info) {
  size_t count = 2, length = 0;
  napi_value arguments[2], result;
  void *handle = nullptr;
  napi_get_cb_info(env, info, &count, arguments, nullptr, nullptr);
  napi_get_buffer_info(env, arguments[0], &handle, &length);
  napi_get_value_string_utf8(env, arguments[1], nullptr, 0, &length);
  std::string text(length + 1, 0);
  napi_get_value_string_utf8(env, arguments[1], &text[0], length + 1, &length);
  NSDictionary *input = [NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:text.data() length:length] options:0 error:nil];
  NSWindow *window = ((__bridge NSView *)*(void **)handle).window;
  NSView *page = pageView(window.contentView.superview);
  if (input[@"items"]) fill(input[@"items"]);
  int64_t answer = -1;
  if (page && pasteboard) {
    CFStringRef name = nullptr;
    PasteboardCopyName(pasteboard, &name);
    TestDrag *drag = [TestDrag new];
    drag.draggingPasteboard = [NSPasteboard pasteboardWithName:(__bridge_transfer NSString *)name];
    drag.draggingDestinationWindow = window;
    drag.draggingLocation = NSMakePoint([input[@"x"] doubleValue], NSHeight(window.contentView.frame) - [input[@"y"] doubleValue]);
    NSString *step = input[@"step"];
    if ([step isEqual:@"enter"]) answer = [page draggingEntered:drag];
    else if ([step isEqual:@"over"]) answer = [page draggingUpdated:drag];
    else if ([step isEqual:@"drop"]) answer = [page performDragOperation:drag];
    else [page draggingExited:drag];
  }
  napi_create_int64(env, answer, &result);
  return result;
}

extern "C" __attribute__((visibility("default"))) napi_value napi_register_module_v1(napi_env env, napi_value) {
  napi_value result = nullptr;
  napi_create_function(env, nullptr, 0, step, nullptr, &result);
  return result;
}
