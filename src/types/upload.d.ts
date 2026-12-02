declare interface UploadSyncResultType {
	total: number;
	uploaded: number;
	skipped: number;
	bytes: number;
	scanMs: number;
	transferMs: number;
}

declare interface UploadProgressPayloadType {
	tabId: string | null;
	current: number;
	total: number;
	uploaded: number;
	skipped: number;
	fileName: string;
}
