// The app's window: the scene it lives on, the system gestures kept off
// the game's own, and the hardware keyboard's arrow keys.

#import <UIKit/UIKit.h>
#import <objc/runtime.h>

// The scene lifecycle. iOS 27 refuses to launch an app built against its
// SDK without one (an Info.plist UIApplicationSceneManifest naming a scene
// delegate), and SDL2 predates scenes: it makes its windows with
// -initWithFrame:, which puts them on no scene, so they would never show.
// HKSceneDelegate is the manifest's delegate (`hearken release --ios`
// writes the manifest), and every window made with -initWithFrame: is moved
// onto the app's one window scene, whether it was made before the scene
// connected (SDL's launch window) or after (the game window). SDL still
// hears background and foreground through the UIApplication notifications,
// which iOS posts under scenes too.

static UIWindowScene *hk_scene;
static NSPointerArray *hk_unplaced_windows;
static NSPointerArray *hk_windows;

static void hk_place_window(UIWindow *window) {
    if (!hk_windows) {
        hk_windows = [NSPointerArray weakObjectsPointerArray];
    }
    [hk_windows addPointer:(__bridge void *)window];
    if (window.windowScene) {
        return;
    }
    if (hk_scene) {
        window.windowScene = hk_scene;
        return;
    }
    if (!hk_unplaced_windows) {
        hk_unplaced_windows = [NSPointerArray weakObjectsPointerArray];
    }
    [hk_unplaced_windows addPointer:(__bridge void *)window];
}

@interface HKSceneDelegate : UIResponder <UIWindowSceneDelegate>
@end

@implementation HKSceneDelegate
- (void)scene:(UIScene *)scene
    willConnectToSession:(__unused UISceneSession *)session
                 options:(__unused UISceneConnectionOptions *)options {
    if (![scene isKindOfClass:[UIWindowScene class]]) {
        return;
    }
    hk_scene = (UIWindowScene *)scene;
    // The window shown last before the scene existed is the one to show now.
    UIWindow *shown = nil;
    for (UIWindow *window in hk_unplaced_windows.allObjects) {
        window.windowScene = hk_scene;
        if (!window.hidden) {
            shown = window;
        }
    }
    hk_unplaced_windows = nil;
    [shown makeKeyAndVisible];
}

- (void)sceneDidDisconnect:(UIScene *)scene {
    if (scene == hk_scene) {
        hk_scene = nil;
    }
}
@end

@interface UIWindow (HKScene)
@end

@implementation UIWindow (HKScene)
+ (void)load {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        SEL original = @selector(initWithFrame:);
        SEL placed = @selector(initHKPlacedWithFrame:);
        Method placed_method = class_getInstanceMethod(self, placed);
        // UIWindow may inherit -initWithFrame: from UIView; give it its own
        // copy first so the exchange never touches every UIView.
        class_addMethod(self, original,
                        method_getImplementation(class_getInstanceMethod(self, original)),
                        method_getTypeEncoding(placed_method));
        method_exchangeImplementations(class_getInstanceMethod(self, original), placed_method);
    });
}

// An init-family name, so ARC gives it initializer ownership; after the
// exchange this calls the original -initWithFrame:.
- (instancetype)initHKPlacedWithFrame:(CGRect)frame {
    UIWindow *window = [self initHKPlacedWithFrame:frame];
    if (window) {
        hk_place_window(window);
    }
    return window;
}
@end

// The game's window: the last one made that has a view controller, which
// is the one SDL made for the game (its launch window is gone by then).
UIWindow *hk_game_window(void) {
    UIWindow *found = nil;
    for (UIWindow *window in hk_windows.allObjects) {
        if (window.rootViewController && !window.hidden) {
            found = window;
        }
    }
    return found;
}

// Ask iOS to defer its edge gestures (Home, Control Center, Notification
// Center) to a second swipe, so a stroke that starts at an edge still
// reaches the game.
void hk_defer_screen_edges(UIViewController *controller) {
    if (!controller) {
        return;
    }
    SEL selector = @selector(preferredScreenEdgesDeferringSystemGestures);
    Method base = class_getInstanceMethod([UIViewController class], selector);
    IMP all_edges = imp_implementationWithBlock(^UIRectEdge(__unused id me) {
        return UIRectEdgeAll;
    });
    class_replaceMethod(object_getClass(controller), selector, all_edges, method_getTypeEncoding(base));
    [controller setNeedsUpdateOfScreenEdgesDeferringSystemGestures];
}

// Keep iOS's three-finger editing gestures off the root view controller.
void hk_no_editing_gestures(UIViewController *controller) {
    if (!controller) {
        return;
    }
    SEL selector = @selector(editingInteractionConfiguration);
    Method base = class_getInstanceMethod([UIResponder class], selector);
    IMP none = imp_implementationWithBlock(^UIEditingInteractionConfiguration(__unused id me) {
        return UIEditingInteractionConfigurationNone;
    });
    class_replaceMethod(object_getClass(controller), selector, none, method_getTypeEncoding(base));
}

// SDL's UIKit key commands synthesize another arrow press beside its
// hardware keyboard path, so a hardware Up or Down would move two rows.
void hk_use_hardware_vertical_arrows(UIViewController *controller) {
    if (!controller) {
        return;
    }
    Class cls = object_getClass(controller);
    SEL selector = @selector(keyCommands);
    Method method = class_getInstanceMethod(cls, selector);
    if (!method) {
        return;
    }
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSArray<UIKeyCommand *> *(*original)(id, SEL) =
            (NSArray<UIKeyCommand *> *(*)(id, SEL))method_getImplementation(method);
        IMP filtered = imp_implementationWithBlock(^NSArray<UIKeyCommand *> *(id receiver) {
            NSArray<UIKeyCommand *> *commands = original(receiver, selector);
            NSMutableArray<UIKeyCommand *> *kept = [NSMutableArray arrayWithCapacity:commands.count];
            for (UIKeyCommand *command in commands) {
                BOOL vertical = [command.input isEqualToString:UIKeyInputUpArrow] ||
                                [command.input isEqualToString:UIKeyInputDownArrow];
                if (!vertical || command.modifierFlags != 0) {
                    [kept addObject:command];
                }
            }
            return kept;
        });
        class_replaceMethod(cls, selector, filtered, method_getTypeEncoding(method));
    });
}

// Ask UIKit to read the supported orientations again, after the game
// changed SDL's SDL_IOS_ORIENTATIONS hint.
void hk_refresh_orientations(void) {
    UIViewController *controller = hk_game_window().rootViewController;
    if (!controller) {
        return;
    }
    if (@available(iOS 16.0, *)) {
        [controller setNeedsUpdateOfSupportedInterfaceOrientations];
    } else {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        [UIViewController attemptRotationToDeviceOrientation];
#pragma clang diagnostic pop
    }
}
