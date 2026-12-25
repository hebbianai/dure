// scripts/qa/mobile-simulator-smoke.mjs --secret-sheet. The only bridge is
// the test recipient below. No network, clipboard or real paired device.
#import "../src-tauri/gen/apple/Sources/dure-mobile/SecretSheet.m"

static NSString *marker;
static BOOL received;
// A failed check reports just its line number, never the input or paths.
static void report(NSInteger line) {
    NSString *path = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/check"];
    [@(line).stringValue writeToFile:path atomically:YES encoding:NSUTF8StringEncoding error:nil];
}
#define require(condition) do { if (!(condition)) { report(__LINE__); abort(); } } while (0)

void dure_secret_finished(uint64_t request, const char *label, int64_t until, const uint8_t *bytes, size_t n) {
    require(!label && !until);
    if (request == 3) {
        require(!bytes && !n);
    } else {
        NSData *expected = [marker dataUsingEncoding:NSUTF8StringEncoding];
        require(n == expected.length && memcmp(expected.bytes, bytes, n) == 0);
        // Request 2 loses its receipt. The UI must already be empty.
        received = request == 1;
    }
}

static void checkStorage(void) {
    NSString *home = NSHomeDirectory();
    NSFileManager *files = NSFileManager.defaultManager;
    NSDirectoryEnumerator *entries = [files enumeratorAtPath:home];
    NSUInteger scanned = 0;
    for (NSString *path in entries) {
        if (![entries.fileAttributes[NSFileType] isEqual:NSFileTypeRegular]) continue;
        NSData *file = [NSData dataWithContentsOfFile:[home stringByAppendingPathComponent:path]];
        require(file != nil);
        for (NSNumber *format in @[@(NSUTF8StringEncoding), @(NSUTF16LittleEndianStringEncoding), @(NSUTF16BigEndianStringEncoding)]) {
            NSData *needle = [marker dataUsingEncoding:format.unsignedIntegerValue];
            require([file rangeOfData:needle options:0 range:NSMakeRange(0, file.length)].location == NSNotFound);
        }
        ++scanned;
    }
    require(scanned > 0);
}

@interface QAApp : UIResponder <UIApplicationDelegate>
@end
@interface Fixture : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@end
@implementation QAApp
- (UISceneConfiguration *)application:(UIApplication *)app configurationForConnectingSceneSession:(UISceneSession *)session
    options:(UISceneConnectionOptions *)options {
    UISceneConfiguration *config = [[UISceneConfiguration alloc] initWithName:nil sessionRole:session.role];
    config.delegateClass = Fixture.class;
    return config;
}
@end
@implementation Fixture
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session options:(UISceneConnectionOptions *)options {
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    self.window.rootViewController = [UIViewController new];
    self.window.overrideUserInterfaceStyle = UIUserInterfaceStyleDark;
    [UIView setAnimationsEnabled:NO];
    [self.window makeKeyAndVisible];
    report(-1);
    // A headless simulator need not become the frontmost window.
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), dispatch_get_main_queue(), ^{ [self run]; });
}
- (void)capture:(NSString *)state width:(NSNumber *)width language:(NSString *)lang words:(NSDictionary *)words {
    NSString *dir = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents"];
    NSDictionary *asked = @{@"label":@"Example only", @"name":@"EXAMPLE", @"command":@"example check --folder ./project/preview --report summary", @"folder":@"/project/examples/preview"};
    UIViewController *parent = self.window.rootViewController;
    report(-2);
    BOOL offer = [state isEqual:@"once"] || [state isEqual:@"until"];
    BOOL refused = [state isEqual:@"reason"];
    NSDictionary *preview = refused ? @{@"reason":@"permission_required"} :
        @{@"agent":@"login-fix", @"card":offer ? @{@"kind":@"offer"} : asked, @"until":@(offer), @"nowMs":@1800000000000};
    DureSecretSheet *controller = [DureSecretSheet new];
    controller.sheet = @{@"preview":preview, @"words":words, @"computer":@"Work computer"};
    [parent addChildViewController:controller];
    controller.view.frame = CGRectMake(0, 0, width.doubleValue, width.intValue == 390 ? 844 : 568);
    [parent.view addSubview:controller.view];
    [controller didMoveToParentViewController:parent];
    [controller captureChanged:nil];
    UILabel *recipient = (UILabel *)controller.stack.arrangedSubviews[1];
    require([recipient.text isEqual:refused ? @"Work computer" : @"login-fix · Work computer"]);
    controller.date.locale = [NSLocale localeWithLocaleIdentifier:lang];
    if ([state isEqual:@"until"]) controller.life.selectedSegmentIndex = 1;
    if (offer) controller.label.text = @"Example only";
    [controller lifetime];
    if (refused) require(!controller.value && !controller.give);
    else require(controller.value.secureTextEntry && !controller.value.hidden);
    if ([state isEqual:@"storage"]) {
        [self checkEntry:controller];
    } else {
        // Only a dots placeholder is ever in a capture. Test input comes later.
        if ([state isEqual:@"dots"]) controller.value.attributedPlaceholder =
            [[NSAttributedString alloc] initWithString:@"••••••••" attributes:@{NSForegroundColorAttributeName:UIColor.labelColor}];
        [controller.view layoutIfNeeded];
        if (!refused) require([controller.give.currentTitle isEqual:words[[state isEqual:@"until"] ? @"give" : @"giveOnce"]]);
        UIView *last = controller.stack.arrangedSubviews.lastObject;
        CGRect button = [last convertRect:last.bounds toView:controller.view];
        require(CGRectGetMaxY(button) <= CGRectGetHeight(controller.view.bounds));
        UIGraphicsImageRenderer *renderer = [[UIGraphicsImageRenderer alloc] initWithBounds:controller.view.bounds];
        NSData *png = [renderer PNGDataWithActions:^(UIGraphicsImageRendererContext *context) {
            [controller.view drawViewHierarchyInRect:controller.view.bounds afterScreenUpdates:YES];
        }];
        NSString *name = [NSString stringWithFormat:@"%@-%@-%@.png", state, width, lang];
        require([png writeToFile:[dir stringByAppendingPathComponent:name] atomically:YES]);
    }
    [controller willMoveToParentViewController:nil];
    [controller.view removeFromSuperview];
    [controller removeFromParentViewController];
}
- (void)checkEntry:(DureSecretSheet *)controller {
    for (int event = 1; event <= 3; ++event) {
        report(-2 - event);
        marker = NSUUID.UUID.UUIDString;
        controller.request = event;
        controller.value.text = marker;
        require(controller.value.text.length > 0);
        if (event == 3) {
            [controller leave:nil];
            require(controller.cover.superview == controller.view);
            [controller returned:nil];
        } else {
            [controller submit];
            require(received == (event == 1));
        }
        require(controller.request == 0 && controller.value.text.length == 0);
        checkStorage();
        marker = nil;
    }
}
- (void)run {
    NSData *data = [NSData dataWithContentsOfURL:[NSBundle.mainBundle URLForResource:@"words" withExtension:@"json"]];
    NSDictionary *words = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    for (NSString *lang in @[@"en", @"ko"]) for (NSNumber *width in @[@320, @390]) {
        for (NSString *state in @[@"empty", @"dots", @"reason", @"once", @"until"]) {
            dispatch_async(dispatch_get_main_queue(), ^{
                [self capture:state width:width language:lang words:words[lang]];
            });
        }
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        [self capture:@"storage" width:@390 language:@"en" words:words[@"en"]];
        report(0);
    });
}
@end

int main(int argc, char *argv[]) {
    @autoreleasepool { return UIApplicationMain(argc, argv, nil, @"QAApp"); }
}
