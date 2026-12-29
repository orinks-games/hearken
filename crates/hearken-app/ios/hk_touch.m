// The touch area: a clear view over SDL's own that VoiceOver focuses.
//
// While VoiceOver's Direct Touch setting is on, the player's fingers reach
// the game. The view also answers VoiceOver's own actions (activate,
// escape, magic tap, Next and Previous in the actions menu, the three-finger
// scroll) for a player who has turned direct touch off. Touches are passed up the
// responder chain to SDL's view, which reports them as finger events; the
// gestures are recognized in Rust (crates/hearken-app/src/touch.rs).
//
// Gestures go through hk_touch_next(); native text edits are read separately.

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

@interface HKTextField : UITextField <UITextFieldDelegate>
@property(nonatomic, copy) NSString *publishedText;
@property(nonatomic) NSUInteger publishedCursor;
@property(nonatomic, strong) NSData *publishedBytes;
@end

@implementation HKTextField

- (BOOL)textFieldShouldReturn:(UITextField *)field {
    if (!field.markedTextRange) {
        hk_touch_push(HK_ACTIVATE);
    }
    return NO;
}

- (BOOL)accessibilityPerformEscape {
    hk_touch_push(HK_ESCAPE);
    return YES;
}

- (NSArray<UIKeyCommand *> *)keyCommands {
    UIKeyCommand *escape = [UIKeyCommand keyCommandWithInput:UIKeyInputEscape
                                              modifierFlags:0
                                                     action:@selector(cancelField:)];
    return [(super.keyCommands ?: @[]) arrayByAddingObject:escape];
}

- (void)cancelField:(__unused UIKeyCommand *)command {
    [self accessibilityPerformEscape];
}

- (BOOL)previousReadyLine:(__unused UIAccessibilityCustomAction *)action {
    hk_touch_push(HK_INCREMENT);
    return YES;
}

- (BOOL)nextReadyLine:(__unused UIAccessibilityCustomAction *)action {
    hk_touch_push(HK_DECREMENT);
    return YES;
}

@end

@interface HKTouchView : UIView
- (void)setTextEntryActive:(BOOL)active;
- (BOOL)setFieldLabel:(NSString *)label text:(NSString *)text cursor:(NSUInteger)cursor
          readyLines:(BOOL)readyLines;
- (const char *)takeFieldEdit:(size_t *)len cursor:(size_t *)cursor;
@end

static __weak HKTouchView *hk_touch_area;

@implementation HKTouchView {
    BOOL _textEntryActive;
    BOOL _softwareKeyboardVisible;
    HKTextField *_field;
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
    self.accessibilityTraits = UIAccessibilityTraitAllowsDirectInteraction;
    if (@available(iOS 17.0, *)) {
        // RequiresActivation would ask for a double tap each time VoiceOver
        // focuses the game again, whatever the player's Direct Touch setting.
        self.accessibilityDirectTouchOptions = UIAccessibilityDirectTouchOptionSilentOnTouch;
    }
    self.accessibilityCustomActions = @[
        [[UIAccessibilityCustomAction alloc] initWithName:NSLocalizedString(@"Next", nil)
                                                  target:self
                                                selector:@selector(nextRow:)],
        [[UIAccessibilityCustomAction alloc] initWithName:NSLocalizedString(@"Previous", nil)
                                                  target:self
                                                selector:@selector(previousRow:)],
    ];
    NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
    [center addObserver:self
               selector:@selector(focusGame:)
                   name:UIAccessibilityVoiceOverStatusDidChangeNotification
                 object:nil];
    [center addObserver:self
               selector:@selector(focusGame:)
                   name:UIApplicationDidBecomeActiveNotification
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
    return !_textEntryActive && !_softwareKeyboardVisible && !_field;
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

// VoiceOver came on, or the player came back from another app: put its
// focus on the game.
- (void)focusGame:(__unused NSNotification *)note {
    if (UIAccessibilityIsVoiceOverRunning()) {
        if (_field) {
            UIAccessibilityPostNotification(UIAccessibilityScreenChangedNotification, _field);
        } else if ([self allowsDirectTouch]) {
            UIAccessibilityPostNotification(UIAccessibilityScreenChangedNotification, self);
        }
    }
}

- (BOOL)setFieldLabel:(NSString *)label text:(NSString *)text cursor:(NSUInteger)cursor
          readyLines:(BOOL)readyLines {
    if (!text) {
        if (_field) {
            HKTextField *closed = _field;
            _field = nil;
            self.isAccessibilityElement = YES;
            closed.accessibilityCustomActions = nil;
            [closed resignFirstResponder];
            [closed removeFromSuperview];
            [self updateDirectTouch];
        }
        return NO;
    }
    UIView *host = self.superview;
    BOOL opening = !_field;
    if (opening) {
        if (!host.window) {
            return NO;
        }
        _field = [[HKTextField alloc] initWithFrame:CGRectZero];
        _field.delegate = _field;
        _field.borderStyle = UITextBorderStyleRoundedRect;
        _field.backgroundColor = UIColor.systemBackgroundColor;
        _field.textColor = UIColor.labelColor;
        _field.autocorrectionType = UITextAutocorrectionTypeNo;
        _field.autocapitalizationType = UITextAutocapitalizationTypeNone;
        _field.spellCheckingType = UITextSpellCheckingTypeNo;
        _field.smartQuotesType = UITextSmartQuotesTypeNo;
        _field.smartDashesType = UITextSmartDashesTypeNo;
        _field.translatesAutoresizingMaskIntoConstraints = NO;
        [host addSubview:_field];
        UILayoutGuide *safe = host.safeAreaLayoutGuide;
        NSLayoutYAxisAnchor *bottom = safe.bottomAnchor;
        if (@available(iOS 15.0, *)) {
            bottom = host.keyboardLayoutGuide.topAnchor;
        }
        [NSLayoutConstraint activateConstraints:@[
            [_field.bottomAnchor constraintEqualToAnchor:bottom constant:-8],
            [_field.leadingAnchor constraintEqualToAnchor:safe.leadingAnchor constant:8],
            [_field.trailingAnchor constraintEqualToAnchor:safe.trailingAnchor constant:-8],
            [_field.heightAnchor constraintEqualToConstant:44],
        ]];
    }
    if (![_field.accessibilityLabel isEqualToString:label]) {
        _field.accessibilityLabel = label;
    }
    BOOL offersReadyLines = readyLines && text.length == 0;
    if (offersReadyLines != (_field.accessibilityCustomActions.count > 0)) {
        _field.accessibilityCustomActions = offersReadyLines ? @[
            [[UIAccessibilityCustomAction alloc] initWithName:NSLocalizedString(@"Previous ready line", nil)
                                                      target:_field
                                                    selector:@selector(previousReadyLine:)],
            [[UIAccessibilityCustomAction alloc] initWithName:NSLocalizedString(@"Next ready line", nil)
                                                      target:_field
                                                    selector:@selector(nextReadyLine:)],
        ] : nil;
    }
    if (opening && ![_field becomeFirstResponder]) {
        [_field removeFromSuperview];
        _field = nil;
        return NO;
    }
    if (opening) {
        self.isAccessibilityElement = NO;
        [self updateDirectTouch];
    }
    if (![_field.publishedText isEqualToString:text] || _field.publishedCursor != cursor) {
        if (![_field.text isEqualToString:text]) {
            _field.text = text;
        }
        UITextPosition *position = [_field positionFromPosition:_field.beginningOfDocument
                                                        offset:(NSInteger)cursor];
        if (position) {
            _field.selectedTextRange = [_field textRangeFromPosition:position toPosition:position];
        }
        _field.publishedText = text;
        _field.publishedCursor = cursor;
    }
    if (opening && UIAccessibilityIsVoiceOverRunning()) {
        UIAccessibilityPostNotification(UIAccessibilityLayoutChangedNotification, _field);
    }
    return YES;
}

- (const char *)takeFieldEdit:(size_t *)len cursor:(size_t *)cursor {
    HKTextField *field = _field;
    if (!field || field.markedTextRange) {
        return NULL;
    }
    NSString *text = field.text ?: @"";
    NSUInteger offset = (NSUInteger)[field offsetFromPosition:field.beginningOfDocument
                                                   toPosition:field.selectedTextRange.start ?: field.endOfDocument];
    if ([text isEqualToString:field.publishedText] && offset == field.publishedCursor) {
        return NULL;
    }
    field.publishedText = text;
    field.publishedCursor = offset;
    field.publishedBytes = [text dataUsingEncoding:NSUTF8StringEncoding];
    *len = field.publishedBytes.length;
    *cursor = offset;
    return *len ? field.publishedBytes.bytes : "";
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

- (BOOL)nextRow:(__unused UIAccessibilityCustomAction *)action {
    hk_touch_push(HK_DECREMENT);
    return YES;
}

- (BOOL)previousRow:(__unused UIAccessibilityCustomAction *)action {
    hk_touch_push(HK_INCREMENT);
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

int32_t hk_touch_set_field(const uint8_t *label, size_t labelLen, const uint8_t *text, size_t len,
                           size_t cursor, int32_t readyLines) {
    if (!text) {
        return [hk_touch_area setFieldLabel:nil text:nil cursor:0 readyLines:NO];
    }
    NSString *name = [[NSString alloc] initWithBytes:label length:labelLen encoding:NSUTF8StringEncoding];
    NSString *value = [[NSString alloc] initWithBytes:text length:len encoding:NSUTF8StringEncoding];
    return [hk_touch_area setFieldLabel:name text:value cursor:cursor readyLines:readyLines != 0];
}

const char *hk_touch_take_field_edit(size_t *len, size_t *cursor) {
    return [hk_touch_area takeFieldEdit:len cursor:cursor];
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
