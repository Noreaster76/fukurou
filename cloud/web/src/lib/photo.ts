// Preparing a photo for upload, in the browser: shrink it to at most
// `maxSide` pixels and re-save it as a JPEG. Re-saving drops everything
// embedded in the original file — notably the GPS location phones record,
// which would reveal where the photo was taken.
export async function preparePhoto(file: File, maxSide = 2000): Promise<Blob> {
	const bitmap = await createImageBitmap(file, { imageOrientation: 'from-image' });
	const scale = Math.min(1, maxSide / Math.max(bitmap.width, bitmap.height));
	const canvas = document.createElement('canvas');
	canvas.width = Math.round(bitmap.width * scale);
	canvas.height = Math.round(bitmap.height * scale);
	canvas.getContext('2d')!.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
	bitmap.close();
	return new Promise((resolve, reject) =>
		canvas.toBlob((b) => (b ? resolve(b) : reject(new Error('Couldn’t read that image.'))), 'image/jpeg', 0.85)
	);
}
