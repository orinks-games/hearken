// The sound session, and the app leaving and coming back.
//
// The session's category is Playback, so the game is heard with the
// ring/silent switch on silent. Leaving the foreground, or a call or alarm
// taking the sound, is reported as "paused"; coming back as "resumed".

#import <AVFoundation/AVFoundation.h>
#import <UIKit/UIKit.h>

enum {
    HK_PAUSED = 10,
    HK_RESUMED = 11,
};

void hk_touch_push(int32_t code);

int32_t hk_lifecycle_wake_audio(void) {
    NSError *error = nil;
    if (![AVAudioSession.sharedInstance setActive:YES error:&error]) {
        NSLog(@"Hearken: the sound session would not start again: %@", error);
        return 0;
    }
    return 1;
}

void hk_lifecycle_install(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        AVAudioSession *session = AVAudioSession.sharedInstance;
        NSError *error = nil;
        if (![session setCategory:AVAudioSessionCategoryPlayback error:&error]) {
            NSLog(@"Hearken: the sound session category was refused: %@", error);
        }
        error = nil;
        if (![session setActive:YES error:&error]) {
            NSLog(@"Hearken: the sound session would not start: %@", error);
        }

        NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
        NSOperationQueue *main = NSOperationQueue.mainQueue;
        [center addObserverForName:AVAudioSessionInterruptionNotification
                            object:session
                             queue:main
                        usingBlock:^(NSNotification *note) {
                            NSNumber *type = note.userInfo[AVAudioSessionInterruptionTypeKey];
                            BOOL began =
                                type.unsignedIntegerValue == AVAudioSessionInterruptionTypeBegan;
                            hk_touch_push(began ? HK_PAUSED : HK_RESUMED);
                        }];
        [center addObserverForName:UIApplicationWillResignActiveNotification
                            object:nil
                             queue:main
                        usingBlock:^(__unused NSNotification *note) { hk_touch_push(HK_PAUSED); }];
        [center addObserverForName:UIApplicationDidBecomeActiveNotification
                            object:nil
                             queue:main
                        usingBlock:^(__unused NSNotification *note) { hk_touch_push(HK_RESUMED); }];
    });
}

void hk_lifecycle_observe_session(void (*foreground_changed)(int32_t)) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
        [center addObserverForName:UIApplicationDidEnterBackgroundNotification
                            object:nil
                             queue:nil
                        usingBlock:^(__unused NSNotification *note) { foreground_changed(0); }];
        [center addObserverForName:UIApplicationWillTerminateNotification
                            object:nil
                             queue:nil
                        usingBlock:^(__unused NSNotification *note) { foreground_changed(0); }];
        [center addObserverForName:UIApplicationWillEnterForegroundNotification
                            object:nil
                             queue:nil
                        usingBlock:^(__unused NSNotification *note) { foreground_changed(1); }];
    });
}

// Open a page in the player's browser; 1 when iOS takes it. SDL's own
// SDL_OpenURL calls the one-argument openURL:, which iOS 18 and later
// refuse for apps built with a recent SDK.
int32_t hk_open_url(const char *address) {
    NSString *text = [NSString stringWithUTF8String:address];
    NSURL *url = text == nil ? nil : [NSURL URLWithString:text];
    UIApplication *app = UIApplication.sharedApplication;
    if (url == nil || ![app canOpenURL:url]) {
        return 0;
    }
    [app openURL:url
                  options:@{}
        completionHandler:^(BOOL opened) {
            if (!opened) {
                NSLog(@"Hearken: iOS did not open the page");
            }
        }];
    return 1;
}
