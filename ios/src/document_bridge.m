// UIKit owns modal presentation and provider access. Rust owns notebook edits and screen state.
#import <PhotosUI/PhotosUI.h>
#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <stdbool.h>

typedef void (*NocturnePickerResult)(const char *path, bool failed);
typedef void (*NocturneIncomingEvent)(int kind);

typedef NS_ENUM(int, NocturnePickerKind) {
    NocturneFile,
    NocturnePdf,
    NocturneImageFile,
    NocturnePhoto,
    NocturneSideStore = -1,
    NocturneAltStore = -2,
    NocturneReleases = -3,
};

typedef NS_ENUM(int, NocturneIncomingKind) {
    NocturneQuickNote,
    NocturneInboxChanged,
    NocturneIncomingFailed,
};

static NocturneIncomingEvent incomingEvent;

void nocturne_ios_set_incoming_handler(NocturneIncomingEvent handler) {
    incomingEvent = handler;
}

static NSURL *createStagingFolder(NSError **error) {
    NSURL *root = [NSURL fileURLWithPath:NSTemporaryDirectory() isDirectory:YES];
    NSURL *folder = [root URLByAppendingPathComponent:NSUUID.UUID.UUIDString isDirectory:YES];
    return [NSFileManager.defaultManager createDirectoryAtURL:folder
                                withIntermediateDirectories:YES attributes:nil error:error] ? folder : nil;
}

@interface NocturneDocumentPicker : NSObject <UIDocumentPickerDelegate, PHPickerViewControllerDelegate, UIAdaptivePresentationControllerDelegate>
@property(nonatomic, weak) UIViewController *presenter;
@property(nonatomic, assign) NocturnePickerResult result;
@end

// UIKit picker delegate properties are weak. Keep one delegate until an import or cancel completes.
static NocturneDocumentPicker *activePicker;

@implementation NocturneDocumentPicker
- (void)finish:(NSURL *)url failed:(BOOL)failed {
    NocturnePickerResult result = self.result;
    self.result = NULL;
    if (activePicker == self) {
        activePicker = nil;
    }
    if (result) {
        result(url.fileSystemRepresentation, failed);
    }
}

- (void)showFiles:(NSArray<UTType *> *)types {
    UIViewController *presenter = self.presenter;
    if (!presenter.view.window || presenter.presentedViewController) {
        [self finish:nil failed:YES];
        return;
    }
    UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:types asCopy:YES];
    picker.delegate = self;
    picker.allowsMultipleSelection = NO;
    [presenter presentViewController:picker animated:YES completion:nil];
    picker.presentationController.delegate = self;
}

- (void)showPhotos {
    UIViewController *presenter = self.presenter;
    if (!presenter.view.window || presenter.presentedViewController) {
        [self finish:nil failed:YES];
        return;
    }
    PHPickerConfiguration *configuration = [[PHPickerConfiguration alloc] init];
    configuration.filter = PHPickerFilter.imagesFilter;
    configuration.selectionLimit = 1;
    PHPickerViewController *picker = [[PHPickerViewController alloc] initWithConfiguration:configuration];
    picker.delegate = self;
    [presenter presentViewController:picker animated:YES completion:nil];
    picker.presentationController.delegate = self;
}

- (void)presentationControllerDidDismiss:(UIPresentationController *)controller {
    [self finish:nil failed:NO];
}

- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    [self finish:nil failed:NO];
}

- (void)documentPicker:(UIDocumentPickerViewController *)controller didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    controller.presentationController.delegate = nil;
    NSURL *source = urls.firstObject;
    if (!source) {
        [self finish:nil failed:YES];
        return;
    }

    // Always own a copy before Rust starts editing the notebook. Never keep a link to a provider URL.
    BOOL scoped = [source startAccessingSecurityScopedResource];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSFileManager *files = NSFileManager.defaultManager;
        NSError *error = nil;
        NSURL *folder = createStagingFolder(&error);
        NSURL *target = [folder URLByAppendingPathComponent:source.lastPathComponent];
        __block BOOL copied = NO;
        if (target) {
            NSFileCoordinator *coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:nil];
            [coordinator coordinateReadingItemAtURL:source options:NSFileCoordinatorReadingWithoutChanges error:&error byAccessor:^(NSURL *readable) {
                copied = [files copyItemAtURL:readable toURL:target error:NULL];
            }];
        }
        if (scoped) {
            [source stopAccessingSecurityScopedResource];
        }
        if (!copied && folder) {
            [files removeItemAtURL:folder error:NULL];
        }
        dispatch_async(dispatch_get_main_queue(), ^{ [self finish:copied ? target : nil failed:!copied]; });
    });
}

- (void)picker:(PHPickerViewController *)picker didFinishPicking:(NSArray<PHPickerResult *> *)results {
    picker.presentationController.delegate = nil;
    [picker dismissViewControllerAnimated:YES completion:nil];
    NSItemProvider *provider = results.firstObject.itemProvider;
    if (!provider) {
        [self finish:nil failed:NO];
        return;
    }
    if (![provider canLoadObjectOfClass:UIImage.class]) {
        [self finish:nil failed:YES];
        return;
    }
    NSString *name = [[provider.suggestedName lastPathComponent] stringByDeletingPathExtension];
    if (name.length == 0 || [name hasPrefix:@"."]) {
        name = @"Photo";
    }
    [provider loadObjectOfClass:UIImage.class completionHandler:^(id<NSItemProviderReading> reading, NSError *error) {
        UIImage *image = !error && [(NSObject *)reading isKindOfClass:UIImage.class] ? (UIImage *)reading : nil;
        if (image && image.imageOrientation != UIImageOrientationUp) {
            UIGraphicsImageRendererFormat *format = [UIGraphicsImageRendererFormat defaultFormat];
            format.scale = image.scale;
            UIGraphicsImageRenderer *renderer = [[UIGraphicsImageRenderer alloc] initWithSize:image.size format:format];
            UIImage *original = image;
            image = [renderer imageWithActions:^(UIGraphicsImageRendererContext *context) {
                (void)context;
                [original drawInRect:(CGRect){CGPointZero, original.size}];
            }];
        }
        NSData *bytes = image ? UIImagePNGRepresentation(image) : nil;
        NSURL *folder = bytes ? createStagingFolder(NULL) : nil;
        NSURL *target = [folder URLByAppendingPathComponent:[name stringByAppendingPathExtension:@"png"]];
        BOOL saved = target && [bytes writeToURL:target options:NSDataWritingAtomic error:NULL];
        if (!saved && folder) {
            [NSFileManager.defaultManager removeItemAtURL:folder error:NULL];
        }
        dispatch_async(dispatch_get_main_queue(), ^{ [self finish:saved ? target : nil failed:!saved]; });
    }];
}
@end

void nocturne_ios_pick_document(UIView *view, NocturnePickerKind kind, NocturnePickerResult result) {
    UIViewController *presenter = view.window.rootViewController;
    if (activePicker || !presenter.view.window || presenter.presentedViewController) {
        result(NULL, true);
        return;
    }

    // The Rust side passes only a destination, never an externally supplied URL.
    if (kind == NocturneSideStore || kind == NocturneAltStore || kind == NocturneReleases) {
        NSURLComponents *url = [NSURLComponents componentsWithString:@"https://github.com/antimajorana/Nocturne/releases/latest"];
        if (kind != NocturneReleases) {
            NSString *source = [url.string stringByAppendingString:@"/download/altstore-source.json"];
            url = [[NSURLComponents alloc] init];
            url.scheme = kind == NocturneSideStore ? @"sidestore" : @"altstore";
            url.host = @"source";
            url.queryItems = @[[NSURLQueryItem queryItemWithName:@"url" value:source]];
        }
        [UIApplication.sharedApplication openURL:url.URL options:@{} completionHandler:^(BOOL success) {
            result(NULL, !success);
        }];
        return;
    }

    NocturneDocumentPicker *picker = [[NocturneDocumentPicker alloc] init];
    picker.presenter = presenter;
    picker.result = result;
    activePicker = picker;
    if (kind == NocturneFile) {
        [picker showFiles:@[UTTypeData]];
    } else if (kind == NocturnePdf) {
        [picker showFiles:@[UTTypePDF]];
    } else if (kind == NocturneImageFile) {
        [picker showFiles:@[UTTypeImage]];
    } else {
        [picker showPhotos];
    }
}

static dispatch_queue_t incomingQueue;

// Document types in Info.plist route the Files and Share sheet's Open In action here.
@interface NocturneAppDelegate : UIResponder <UIApplicationDelegate>
@end

@implementation NocturneAppDelegate
- (BOOL)application:(UIApplication *)application didFinishLaunchingWithOptions:(NSDictionary<UIApplicationLaunchOptionsKey, id> *)options {
    // Let UIKit deliver a cold-launch URL to openURL:options: after startup.
    // Processing it in both callbacks would create two notes for one tap.
    NSLog(@"Nocturne URL delegate ready");
    return YES;
}

- (BOOL)application:(UIApplication *)application openURL:(NSURL *)url options:(NSDictionary<UIApplicationOpenURLOptionsKey, id> *)options {
    NSLog(@"Nocturne URL delegate received an open request");
    if (!incomingEvent) {
        return NO;
    }
    // Accept the same host with an empty path or a normalized root slash.
    if ([url.scheme.lowercaseString isEqualToString:@"nocturne"] && [url.host.lowercaseString isEqualToString:@"quick-note"] &&
        (url.path.length == 0 || [url.path isEqualToString:@"/"]) && !url.user && !url.password && !url.port && !url.query && !url.fragment) {
        incomingEvent(NocturneQuickNote);
        return YES;
    }
    if (!url.isFileURL || url.lastPathComponent.length == 0) {
        return NO;
    }
    if (!incomingQueue) {
        incomingQueue = dispatch_queue_create("nocturne.incoming-document", DISPATCH_QUEUE_SERIAL);
    }
    BOOL scoped = [url startAccessingSecurityScopedResource];
    dispatch_async(incomingQueue, ^{
        NSFileManager *files = NSFileManager.defaultManager;
        NSURL *documents = [files URLsForDirectory:NSDocumentDirectory inDomains:NSUserDomainMask].firstObject;
        // UIKit alone creates Documents/Inbox. A security-scoped file outside
        // it must first be copied to an app-owned location before access ends.
        NSURL *systemInbox = [documents URLByAppendingPathComponent:@"Inbox" isDirectory:YES];
        NSURL *staging = [documents URLByAppendingPathComponent:@".Nocturne-Imports" isDirectory:YES];
        NSString *parent = url.URLByDeletingLastPathComponent.URLByResolvingSymlinksInPath.path;
        __block BOOL staged = [parent isEqualToString:systemInbox.URLByResolvingSymlinksInPath.path] ||
                              [parent isEqualToString:staging.URLByResolvingSymlinksInPath.path];
        if (!staged && [files createDirectoryAtURL:staging withIntermediateDirectories:YES attributes:nil error:NULL]) {
            NSString *firstName = url.lastPathComponent;
            if ([firstName hasPrefix:@"."]) {
                firstName = [@"Imported " stringByAppendingString:firstName];
            }
            NSURL *target = [staging URLByAppendingPathComponent:firstName];
            NSString *stem = [firstName stringByDeletingPathExtension];
            NSString *extension = [firstName pathExtension];
            for (NSUInteger suffix = 2; [files fileExistsAtPath:target.path]; suffix++) {
                NSString *unique = [NSString stringWithFormat:@"%@-%lu", stem, (unsigned long)suffix];
                target = [staging URLByAppendingPathComponent:extension.length ? [unique stringByAppendingPathExtension:extension] : unique];
            }
            NSURL *temporary = [staging URLByAppendingPathComponent:[@".incoming-" stringByAppendingString:NSUUID.UUID.UUIDString]];
            NSFileCoordinator *coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:nil];
            [coordinator coordinateReadingItemAtURL:url options:NSFileCoordinatorReadingWithoutChanges error:NULL byAccessor:^(NSURL *readable) {
                if ([files copyItemAtURL:readable toURL:temporary error:NULL]) {
                    staged = [files moveItemAtURL:temporary toURL:target error:NULL];
                }
                if (!staged) {
                    [files removeItemAtURL:temporary error:NULL];
                }
            }];
        }
        if (scoped) {
            [url stopAccessingSecurityScopedResource];
        }
        dispatch_async(dispatch_get_main_queue(), ^{ incomingEvent(staged ? NocturneInboxChanged : NocturneIncomingFailed); });
    });
    return YES;
}
@end
