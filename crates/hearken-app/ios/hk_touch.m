// The touch area: a clear view over SDL's own that VoiceOver focuses.
//
// When VoiceOver allows direct touch, the player's fingers reach the
// game. The view also answers VoiceOver's own actions (activate,
// escape, magic tap, the adjustable swipes, the three-finger scroll) for a
// player who has turned direct touch off. Touches are passed up the
// responder chain to SDL's view, which reports them as finger events; the
// gestures are recognized in Rust (crates/hearken-app/src/touch.rs).
//
// Everything this file reports is a plain number in a queue the game loop
// drains with hk_touch_next().

#import <GameController/GameController.h>
#import <UIKit/UIKit.h>
#import <os/lock.h>

enum {
    HK_ACTIVATE = 1,
    HK_ESCAPE = 2,
    HK_MAGIC_TAP = 3,
    HK_INCREMENT = 4,
    HK_DECREMENT = 5,
    HK_SCROLL_UP = 6,
    HK_SCROLL_DOWN = 7,
    HK_SCROLL_LEFT = 8,
    HK_SCROLL_RIGHT = 9,
    HK_PAUSED = 10,
    HK_RESUMED = 11,
    HK_KEYBOARD_CHANGED = 12,
    HK_PREVIOUS_CHARACTER = 13,
    HK_NEXT_CHARACTER = 14,
};

#define HK_QUEUE_CAPACITY 64

static int32_t hk_queue[HK_QUEUE_CAPACITY];
static unsigned hk_head = 0;
static unsigned hk_len = 0;
static os_unfair_lock hk_lock = OS_UNFAIR_LOCK_INIT;

void hk_touch_push(int32_t code) {
    os_unfair_lock_lock(&hk_lock);
    if (hk_len < HK_QUEUE_CAPACITY) {
        hk_queue[(hk_head + hk_len) % HK_QUEUE_CAPACITY] = code;
        hk_len++;
    }
    os_unfair_lock_unlock(&hk_lock);
}

// The next queued code, or 0 when there is none.
int32_t hk_touch_next(void) {
    int32_t code = 0;
    os_unfair_lock_lock(&hk_lock);
    if (hk_len > 0) {
        code = hk_queue[hk_head];
        hk_head = (hk_head + 1) % HK_QUEUE_CAPACITY;
        hk_len--;
    }
    os_unfair_lock_unlock(&hk_lock);
    return code;
}

// Haptics. The generators are made on first use and kept prepared.

static UIImpactFeedbackGenerator *hk_light;
static UIImpactFeedbackGenerator *hk_medium;
static UINotificationFeedbackGenerator *hk_notification;

void hk_touch_haptic(int kind) {
    if (!NSThread.isMainThread) {
        dispatch_async(dispatch_get_main_queue(), ^{ hk_touch_haptic(kind); });
        return;
    }
    if (!hk_light) {
        hk_light = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleLight];
        hk_medium = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleMedium];
        hk_notification = [[UINotificationFeedbackGenerator alloc] init];
    }
    switch (kind) {
    case 0:
        [hk_light impactOccurred];
        [hk_light prepare];
        break;
    case 1:
        [hk_medium impactOccurred];
        [hk_medium prepare];
        break;
    case 2:
        [hk_notification notificationOccurred:UINotificationFeedbackTypeSuccess];
        break;
    case 3:
        [hk_notification notificationOccurred:UINotificationFeedbackTypeWarning];
        break;
    case 4:
        [hk_notification notificationOccurred:UINotificationFeedbackTypeError];
        break;
    default:
        break;
    }
}

int32_t hk_keyboard_connected(void) {
    if (@available(iOS 14.0, *)) {
        return GCKeyboard.coalescedKeyboard != nil;
    }
    return 0;
}

int32_t hk_voiceover_running(void) {
    return UIAccessibilityIsVoiceOverRunning();
}

@interface HKTouchView : UIView
- (void)setTextEntryActive:(BOOL)active;
@end

static __weak HKTouchView *hk_touch_area;

@implementation HKTouchView {
    BOOL _textEntryActive;
    BOOL _softwareKeyboardVisible;
}

- (instancetype)initWithFrame:(CGRect)frame {
    self = [super initWithFrame:frame];
    if (!self) {
        return nil;
    }
    self.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    self.backgroundColor = UIColor.clearColor;
    self.multipleTouchEnabled = YES;
    self.isAccessibilityElement = YES;
    self.accessibilityTraits =
        UIAccessibilityTraitAllowsDirectInteraction | UIAccessibilityTraitAdjustable;
    if (@available(iOS 17.0, *)) {
        self.accessibilityDirectTouchOptions = UIAccessibilityDirectTouchOptionRequiresActivation;
    }
    NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
    [center addObserver:self
               selector:@selector(voiceOverChanged:)
                   name:UIAccessibilityVoiceOverStatusDidChangeNotification
                 object:nil];
    [center addObserver:self
               selector:@selector(keyboardWillShow:)
                   name:UIKeyboardWillShowNotification
                 object:nil];
    [center addObserver:self
               selector:@selector(keyboardDidHide:)
                   name:UIKeyboardDidHideNotification
                 object:nil];
    if (@available(iOS 14.0, *)) {
        [center addObserver:self
                   selector:@selector(keyboardChanged:)
                       name:GCKeyboardDidConnectNotification
                     object:nil];
        [center addObserver:self
                   selector:@selector(keyboardChanged:)
                       name:GCKeyboardDidDisconnectNotification
                     object:nil];
    }
    return self;
}

- (void)dealloc {
    [NSNotificationCenter.defaultCenter removeObserver:self];
}

- (BOOL)allowsDirectTouch {
    return !_textEntryActive && !_softwareKeyboardVisible;
}

- (void)updateDirectTouch {
    UIAccessibilityTraits traits = self.accessibilityTraits;
    BOOL allowsDirectTouch = [self allowsDirectTouch];
    UIAccessibilityTraits next = allowsDirectTouch
        ? traits | UIAccessibilityTraitAllowsDirectInteraction
        : traits & ~UIAccessibilityTraitAllowsDirectInteraction;
    if (next == traits) {
        return;
    }
    self.accessibilityTraits = next;
    if (allowsDirectTouch && self.window && UIAccessibilityIsVoiceOverRunning()) {
        UIAccessibilityPostNotification(UIAccessibilityLayoutChangedNotification, self);
    }
}

- (void)setTextEntryActive:(BOOL)active {
    _textEntryActive = active;
    [self updateDirectTouch];
}

- (void)keyboardWillShow:(__unused NSNotification *)note {
    _softwareKeyboardVisible = YES;
    [self updateDirectTouch];
}

- (void)keyboardDidHide:(__unused NSNotification *)note {
    _softwareKeyboardVisible = NO;
    [self updateDirectTouch];
}

// VoiceOver came on: put its focus on the game.
- (void)voiceOverChanged:(__unused NSNotification *)note {
    if ([self allowsDirectTouch] && UIAccessibilityIsVoiceOverRunning()) {
        UIAccessibilityPostNotification(UIAccessibilityScreenChangedNotification, self);
    }
}

- (void)keyboardChanged:(__unused NSNotification *)note {
    hk_touch_push(HK_KEYBOARD_CHANGED);
}

// Three-finger taps are the game's, not undo, copy and paste.
- (UIEditingInteractionConfiguration)editingInteractionConfiguration {
    return UIEditingInteractionConfigurationNone;
}

// Touches go on to SDL's view underneath, which turns them into the finger
// events the recognizer reads. UIView's own implementation forwards them
// up the responder chain, and this view's next responder is SDL's view.

- (BOOL)accessibilityActivate {
    hk_touch_push(HK_ACTIVATE);
    return YES;
}

- (void)accessibilityIncrement {
    hk_touch_push(HK_INCREMENT);
}

- (void)accessibilityDecrement {
    hk_touch_push(HK_DECREMENT);
}

- (NSArray<UIAccessibilityCustomAction *> *)accessibilityCustomActions {
    if (!_textEntryActive) {
        return [super accessibilityCustomActions];
    }
    return @[
        [[UIAccessibilityCustomAction alloc] initWithName:NSLocalizedString(@"Previous character", nil)
                                                   target:self
                                                 selector:@selector(previousCharacter:)],
        [[UIAccessibilityCustomAction alloc] initWithName:NSLocalizedString(@"Next character", nil)
                                                   target:self
                                                 selector:@selector(nextCharacter:)],
    ];
}

- (BOOL)previousCharacter:(__unused UIAccessibilityCustomAction *)action {
    if (!_textEntryActive) {
        return NO;
    }
    hk_touch_push(HK_PREVIOUS_CHARACTER);
    return YES;
}

- (BOOL)nextCharacter:(__unused UIAccessibilityCustomAction *)action {
    if (!_textEntryActive) {
        return NO;
    }
    hk_touch_push(HK_NEXT_CHARACTER);
    return YES;
}

- (BOOL)accessibilityPerformEscape {
    hk_touch_push(HK_ESCAPE);
    return YES;
}

- (BOOL)accessibilityPerformMagicTap {
    hk_touch_push(HK_MAGIC_TAP);
    return YES;
}

- (BOOL)accessibilityScroll:(UIAccessibilityScrollDirection)direction {
    switch (direction) {
    case UIAccessibilityScrollDirectionUp:
        hk_touch_push(HK_SCROLL_UP);
        return YES;
    case UIAccessibilityScrollDirectionDown:
        hk_touch_push(HK_SCROLL_DOWN);
        return YES;
    case UIAccessibilityScrollDirectionLeft:
        hk_touch_push(HK_SCROLL_LEFT);
        return YES;
    case UIAccessibilityScrollDirectionRight:
        hk_touch_push(HK_SCROLL_RIGHT);
        return YES;
    default:
        return NO;
    }
}

@end

// hk_window.m.
UIWindow *hk_game_window(void);
void hk_defer_screen_edges(UIViewController *controller);
void hk_no_editing_gestures(UIViewController *controller);
void hk_use_hardware_vertical_arrows(UIViewController *controller);

void hk_touch_set_text_entry(int32_t active) {
    [hk_touch_area setTextEntryActive:active != 0];
}

// Lay the touch area over SDL's view. `label` is what VoiceOver calls it:
// the game's name. Returns 1 when the area is in place.
int32_t hk_touch_install(const char *label) {
    UIWindow *window = hk_game_window();
    UIView *host = window.rootViewController.view;
    if (!host) {
        return 0;
    }
    HKTouchView *area = [[HKTouchView alloc] initWithFrame:host.bounds];
    area.accessibilityLabel = label ? [NSString stringWithUTF8String:label] : nil;
    [host addSubview:area];
    hk_touch_area = area;
    hk_defer_screen_edges(window.rootViewController);
    hk_no_editing_gestures(window.rootViewController);
    hk_use_hardware_vertical_arrows(window.rootViewController);
    UIAccessibilityPostNotification(UIAccessibilityScreenChangedNotification, area);
    return 1;
}
