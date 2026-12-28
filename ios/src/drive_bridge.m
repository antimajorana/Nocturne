// Drive file selection, scoped grants and coordinated document updates.
#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <stdbool.h>

static NSString *NocturneBookmarkKey(NSString *identifier) {
    return [@"NocturneDriveBookmark-" stringByAppendingString:identifier];
}

static NSString *NocturneRememberDriveURL(NSURL *url) {
    if (!url.isFileURL) {
        return nil;
    }
    BOOL scoped = [url startAccessingSecurityScopedResource];
    if (!scoped) {
        return nil;
    }
    NSData *bookmark = [url bookmarkDataWithOptions:NSURLBookmarkCreationMinimalBookmark
                      includingResourceValuesForKeys:nil relativeToURL:nil error:NULL];
    [url stopAccessingSecurityScopedResource];
    if (!bookmark) {
        return nil;
    }
    NSString *identifier = NSUUID.UUID.UUIDString;
    [NSUserDefaults.standardUserDefaults setObject:bookmark forKey:NocturneBookmarkKey(identifier)];
    return identifier;
}

void nocturne_ios_drive_forget(const char *identifier) {
    if (identifier) {
        NSString *key = NocturneBookmarkKey([NSString stringWithUTF8String:identifier]);
        [NSUserDefaults.standardUserDefaults removeObjectForKey:key];
    }
}

// Read and replace are called off the main thread. A replacement is accepted
// only if the remote bytes still equal the exact snapshot read by the worker.
int nocturne_ios_drive_access(const char *identifier, const char *original, const char *updated) {
    @autoreleasepool {
        if (!identifier || !original) {
            return 1;
        }
        NSString *key = NocturneBookmarkKey([NSString stringWithUTF8String:identifier]);
        NSData *bookmark = [NSUserDefaults.standardUserDefaults dataForKey:key];
        if (!bookmark) {
            return 1;
        }
        BOOL stale = NO;
        NSURL *url = [NSURL URLByResolvingBookmarkData:bookmark options:(NSURLBookmarkResolutionWithoutUI | NSURLBookmarkResolutionWithoutImplicitStartAccessing)
                    relativeToURL:nil bookmarkDataIsStale:&stale error:NULL];
        if (!url.isFileURL) {
            return 1;
        }
        BOOL scoped = [url startAccessingSecurityScopedResource];
        if (!scoped) {
            return 1;
        }
        if (stale) {
            NSData *refreshed = [url bookmarkDataWithOptions:NSURLBookmarkCreationMinimalBookmark
                                includingResourceValuesForKeys:nil relativeToURL:nil error:NULL];
            if (refreshed) {
                [NSUserDefaults.standardUserDefaults setObject:refreshed forKey:key];
            }
        }
        NSURL *snapshot = [NSURL fileURLWithFileSystemRepresentation:original isDirectory:NO relativeToURL:nil];
        // The snapshot is at root/.nocturne-sync-stage/<run>/original.zip.
        NSURL *notebooks = snapshot.URLByDeletingLastPathComponent.URLByDeletingLastPathComponent.URLByDeletingLastPathComponent;
        NSString *prefix = [notebooks.URLByResolvingSymlinksInPath.path stringByAppendingString:@"/"];
        if ([url.URLByResolvingSymlinksInPath.path hasPrefix:prefix]) {
            [url stopAccessingSecurityScopedResource];
            return 4;
        }
        NSFileCoordinator *coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:nil];
        NSFileManager *files = NSFileManager.defaultManager;
        __block int result = 2;
        NSError *coordinationError = nil;
        if (!updated) {
            [coordinator coordinateReadingItemAtURL:url options:NSFileCoordinatorReadingWithoutChanges
                            error:&coordinationError byAccessor:^(NSURL *readable) {
                NSNumber *regular = nil;
                NSNumber *size = nil;
                [readable getResourceValue:&regular forKey:NSURLIsRegularFileKey error:NULL];
                [readable getResourceValue:&size forKey:NSURLFileSizeKey error:NULL];
                if (regular.boolValue && size && size.unsignedLongLongValue <= 2147483648ULL &&
                    [files copyItemAtURL:readable toURL:snapshot error:NULL]) {
                    result = 0;
                }
            }];
        } else {
            NSURL *replacement = [NSURL fileURLWithFileSystemRepresentation:updated isDirectory:NO relativeToURL:nil];
            [coordinator coordinateWritingItemAtURL:url options:NSFileCoordinatorWritingForReplacing
                           error:&coordinationError byAccessor:^(NSURL *writable) {
                if (![files contentsEqualAtPath:snapshot.path andPath:writable.path]) {
                    result = 3;
                    return;
                }
                // NSFileManager requires the replacement to be on the same volume.
                NSURL *directory = [files URLForDirectory:NSItemReplacementDirectory
                        inDomain:NSUserDomainMask appropriateForURL:writable create:YES error:NULL];
                if (!directory) {
                    return;
                }
                NSURL *temporary = [directory URLByAppendingPathComponent:writable.lastPathComponent];
                if ([files copyItemAtURL:replacement toURL:temporary error:NULL] &&
                    [files replaceItemAtURL:writable withItemAtURL:temporary backupItemName:nil
                                    options:0 resultingItemURL:NULL error:NULL]) {
                    result = 0;
                }
                [files removeItemAtURL:directory error:NULL];
            }];
        }
        [url stopAccessingSecurityScopedResource];
        return coordinationError ? 2 : result;
    }
}

// This picker never copies an existing sync file into the app's Inbox. A new
// document is exported once. Only Open provides a persistent scope.
typedef void (*NocturneDriveResult)(const char *identifier, bool failed, bool exported);

@interface NocturneDrivePicker : NSObject <UIDocumentPickerDelegate, UIAdaptivePresentationControllerDelegate>
@property(nonatomic, assign) NocturneDriveResult callback;
@property(nonatomic, strong) NSURL *temporary;
@end

static NocturneDrivePicker *activeDrivePicker;

@implementation NocturneDrivePicker

- (void)finish:(NSURL *)url failed:(BOOL)failed {
    if (activeDrivePicker != self) {
        return;
    }
    NocturneDriveResult callback = self.callback;
    NSString *identifier = nil;
    BOOL exporting = self.temporary != nil;
    if (url && !failed && !exporting) {
        identifier = NocturneRememberDriveURL(url);
    }
    if (self.temporary) {
        [NSFileManager.defaultManager removeItemAtURL:self.temporary error:NULL];
    }
    activeDrivePicker = nil;
    callback(identifier.UTF8String, failed || (url && !exporting && !identifier), url && exporting && !failed);
}

- (void)documentPicker:(UIDocumentPickerViewController *)controller didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    [self finish:urls.firstObject failed:urls.count != 1];
}

- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    [self finish:nil failed:NO];
}

- (void)presentationControllerDidDismiss:(UIPresentationController *)controller {
    [self finish:nil failed:NO];
}

@end

bool nocturne_ios_drive_pick(const void *viewPointer, const char *temporary, NocturneDriveResult callback) {
    UIView *view = (__bridge UIView *)viewPointer;
    UIViewController *presenter = view.window.rootViewController;
    if (!presenter || presenter.presentedViewController || activeDrivePicker || !callback) {
        return false;
    }
    NocturneDrivePicker *delegate = [NocturneDrivePicker new];
    delegate.callback = callback;
    UIDocumentPickerViewController *picker = nil;
    if (temporary) {
        NSURL *source = [NSURL fileURLWithFileSystemRepresentation:temporary isDirectory:NO relativeToURL:nil];
        delegate.temporary = source;
        picker = [[UIDocumentPickerViewController alloc] initForExportingURLs:@[source] asCopy:YES];
    } else {
        picker = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:@[UTTypeZIP] asCopy:NO];
    }
    if (!picker) {
        return false;
    }
    picker.delegate = delegate;
    picker.allowsMultipleSelection = NO;
    picker.modalPresentationStyle = UIModalPresentationFormSheet;
    picker.presentationController.delegate = delegate;
    activeDrivePicker = delegate;
    [presenter presentViewController:picker animated:YES completion:nil];
    return true;
}
