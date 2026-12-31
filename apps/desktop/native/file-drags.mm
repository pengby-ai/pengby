// Files dragged onto a window that are not on the drag yet as it arrives.
//
// Chromium reads what a drag carries once, as it enters a page. When a source
// lists its files only after that, the page sees none for the whole drag, at
// most the text beside them, which for a file is its bare name.
//
// This goes in front of the view that takes Chromium's drags and looks again,
// on the drag's own pasteboard, while such a drag moves over the page. Once a
// file is there, the drag enters the page a second time, and the page gets
// the file as it gets one from Finder. No path is handed to anyone, and a drag
// that brings its files at once, or none at all, goes through as it came.
#import <AppKit/AppKit.h>
#import <objc/runtime.h>

// The one call this needs of Node-API, whose binary interface is stable, so
// building it needs no copy of Node's headers.
typedef struct napi_env__ *napi_env;
typedef struct napi_value__ *napi_value;
extern "C" int napi_get_boolean(napi_env env, bool value, napi_value *result);

typedef NSDragOperation (*Track)(id, SEL, id<NSDraggingInfo>);
typedef void (*Leave)(id, SEL, id<NSDraggingInfo>);
static Track entered, updated;
static Leave exited;

/** Seconds between two looks at one drag. */
static const NSTimeInterval kLookAgain = 0.1;

/** When a view may look again at the drag over it; none when it need not. */
static const char kNextLook = 0;
static void lookAgain(id view, BOOL again) {
  NSNumber *next = again ? @(NSProcessInfo.processInfo.systemUptime + kLookAgain) : nil;
  objc_setAssociatedObject(view, &kNextLook, next, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
}

/** Whether Chromium finds a file on this drag, by the rule it applies. */
static BOOL bringsFiles(id<NSDraggingInfo> drag) {
  for (NSPasteboardItem *item in drag.draggingPasteboard.pasteboardItems) {
    NSString *url = [item stringForType:NSPasteboardTypeFileURL];
    if (url && [NSURL URLWithString:url].filePathURL) return YES;
  }
  return NO;
}

static NSDragOperation dragEntered(id view, SEL selector, id<NSDraggingInfo> drag) {
  // The app's own drags hold from the start all they ever will.
  lookAgain(view, !drag.draggingSource && !bringsFiles(drag));
  return entered(view, selector, drag);
}

static NSDragOperation dragUpdated(id view, SEL selector, id<NSDraggingInfo> drag) {
  NSNumber *next = objc_getAssociatedObject(view, &kNextLook);
  if (next && NSProcessInfo.processInfo.systemUptime >= next.doubleValue) {
    BOOL files = bringsFiles(drag);
    lookAgain(view, !files);
    if (files) {
      exited(view, @selector(draggingExited:), drag);
      return entered(view, @selector(draggingEntered:), drag);
    }
  }
  return updated(view, selector, drag);
}

/** The view's own method, not one it inherits. */
static Method ownMethod(Class view, SEL selector) {
  Method method = class_getInstanceMethod(view, selector);
  return method && method != class_getInstanceMethod(class_getSuperclass(view), selector) ? method : nullptr;
}

/** NO, with nothing changed, when this Chromium has no such view. */
static bool install() {
  if (entered) return true;
  Class view = NSClassFromString(@"WebContentsViewCocoa");
  Method enter = ownMethod(view, @selector(draggingEntered:));
  Method update = ownMethod(view, @selector(draggingUpdated:));
  Method leave = ownMethod(view, @selector(draggingExited:));
  if (!enter || !update || !leave) return false;
  exited = (Leave)method_getImplementation(leave);
  entered = (Track)method_setImplementation(enter, (IMP)dragEntered);
  updated = (Track)method_setImplementation(update, (IMP)dragUpdated);
  return true;
}

/** The module is `true` once the app's windows take such drags. */
extern "C" __attribute__((visibility("default"))) napi_value napi_register_module_v1(napi_env env, napi_value) {
  napi_value result = nullptr;
  napi_get_boolean(env, install(), &result);
  return result;
}
